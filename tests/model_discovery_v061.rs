//! Comprehensive tests for Nico Agents v0.6.1 — Dynamic Model Discovery.
//!
//! Covers DeepSeek & OpenAI Codex dynamic catalog discovery, production
//! `deepseek-flash` regression, partial metadata & unknown future models,
//! local caching/expiry/corruption/scope isolation, HTTP error preservation &
//! backoff, per-model overrides & legacy v0.6.0 compatibility, independent
//! Awake/Dreaming/Compaction models & segmented compaction, CLI (`nico models`,
//! `nico status`, offline `nico doctor`), onboarding picker, and 4-language UI.

mod support;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use nico_agents::{
    agent::{self, Mode, RunOptions},
    config::Config,
    context::{ContextWindowSource, compute_thresholds},
    model::ImageSupport,
    models::{
        self, CACHE_FORMAT_VERSION, CacheStatus, CapabilityState, ModelAvailability,
        ProviderCatalogCache,
    },
    runtime::now_ms,
    setup,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use support::{Fixture, MockServer, Response, sse_data, sse_text};

fn fake_jwt(account_id: &str, exp_secs: u64) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(
        json!({
            "exp": exp_secs,
            "https://api.openai.com/auth": {
                "chatgpt_account_id": account_id
            }
        })
        .to_string()
        .as_bytes(),
    );
    format!("{header}.{payload}.sig")
}

fn write_openai_cred(dir: &Path, account_id: &str, exp_secs: u64, refresh_token: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let cred = json!({
        "access_token": fake_jwt(account_id, exp_secs),
        "refresh_token": refresh_token,
        "expires_at": exp_secs * 1000,
        "chatgpt_account_id": account_id,
    });
    std::fs::write(dir.join("openai.json"), cred.to_string()).unwrap();
}

fn deepseek_catalog_json(flash_window: usize) -> Value {
    json!({
        "object": "list",
        "data": [
            {
                "id": "deepseek-flash",
                "object": "model",
                "owned_by": "deepseek",
                "name": "DeepSeek-V4.1-Flash",
                "context_window": flash_window,
                "max_output_tokens": 393216,
                "input_modalities": ["text", "image"],
                "output_modalities": ["text"],
                "effort": {
                    "supported_levels": ["low", "high", "max"],
                    "default_level": "high"
                },
                "api_capabilities": {
                    "anthropic_messages": {
                        "system_prompt_update": "in-history",
                        "tool_update": "addition-only"
                    }
                },
                "experimental_future_field": "ignored-cleanly"
            },
            {
                "id": "deepseek-v4-pro",
                "object": "model",
                "owned_by": "deepseek",
                "name": "DeepSeek-V4-Pro",
                "context_window": 1048576,
                "max_output_tokens": 393216,
                "input_modalities": ["text"],
                "output_modalities": ["text"],
                "effort": {
                    "supported_levels": ["low", "high", "max"],
                    "default_level": "high"
                }
            },
            {
                "id": "deepseek-future-2m",
                "object": "model",
                "owned_by": "deepseek",
                "name": "DeepSeek-Future-2M",
                "context_window": 2097152,
                "max_output_tokens": 262144,
                "input_modalities": ["text", "image"]
            }
        ]
    })
}

fn openai_codex_catalog_json() -> Value {
    json!({
        "models": [
            {
                "slug": "gpt-6.2-sol",
                "display_name": "GPT-6.2-Sol",
                "description": "Flagship long-context Codex model",
                "visibility": "list",
                "supported_in_api": true,
                "priority": 1,
                "context_window": 500000,
                "max_context_window": 872000,
                "effective_context_window_percent": 95,
                "default_reasoning_level": "low",
                "supported_reasoning_levels": [
                    {"effort": "low", "description": "Fast"},
                    {"effort": "medium", "description": "Balanced"},
                    {"effort": "high", "description": "Deep"},
                    {"effort": "xhigh", "description": "Extra deep"},
                    {"effort": "max", "description": "Maximum"}
                ],
                "input_modalities": ["text", "image"],
                "supports_parallel_tool_calls": true,
                "minimal_client_version": "0.166.0",
                "future_codex_attr": {"v": 99}
            },
            {
                "slug": "gpt-6.2-astra",
                "display_name": "GPT-6.2-Astra",
                "visibility": "list",
                "supported_in_api": true,
                "priority": 2,
                "context_window": 272000,
                "max_context_window": 872000,
                "auto_compact_token_limit": 240000,
                "default_reasoning_level": "medium",
                "supported_reasoning_levels": [
                    {"effort": "low", "description": ""},
                    {"effort": "medium", "description": ""},
                    {"effort": "high", "description": ""}
                ],
                "input_modalities": ["text", "image"],
                "supports_parallel_tool_calls": true
            },
            {
                "slug": "codex-hidden-review",
                "display_name": "Codex Hidden Review",
                "visibility": "hide",
                "supported_in_api": true,
                "priority": 9,
                "context_window": 272000
            },
            {
                "slug": "gpt-retired-demo",
                "display_name": "Retired Demo",
                "visibility": "none",
                "supported_in_api": false,
                "priority": 20,
                "context_window": 128000
            }
        ]
    })
}

fn nico_cmd(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_nico-agents"));
    cmd.env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_DATA_HOME", dir.join("data"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env_remove("NICO_CONFIG")
        .env_remove("NICO_LANG")
        .env_remove("NICO_PROVIDER")
        .env_remove("NICO_MODEL")
        .env_remove("NICO_CONTEXT_WINDOW_TOKENS")
        .env_remove("DEEPSEEK_API_KEY");
    cmd
}

// ---------------------------------------------------------------------------
// 1. Production regression test: `deepseek-flash` discovered dynamically!
// ---------------------------------------------------------------------------

#[tokio::test]
async fn regression_deepseek_flash_discovers_real_window_dynamically_not_32k_fallback() {
    let fixture = Fixture::new();
    // Use a distinctive dynamic capacity (786_432) that differs from both the 32,768
    // fallback AND the built-in 1,048,576 value, proving the real dynamic discovery
    // HTTP code path is what populated the capability — not the static table!
    let dynamic_window = 786_432usize;
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let chat_calls_srv = chat_calls.clone();

    let mock = MockServer::start_raw(move |req| {
        if req.method == "GET" && req.path == "/models" {
            assert_eq!(
                req.headers.get("authorization").map(String::as_str),
                Some("Bearer test-key")
            );
            return Response::json(200, &deepseek_catalog_json(dynamic_window));
        }
        if req.method == "POST" && req.path == "/chat/completions" {
            chat_calls_srv.fetch_add(1, Ordering::SeqCst);
            // Report 34,400 input tokens (the exact production scenario that previously
            // hit 105% of 32,768 fallback and triggered premature compaction).
            return Response::sse(&[
                &sse_data(&json!({"choices":[{"delta":{"content":"Flash reply OK"}}]})),
                &sse_data(&json!({
                    "choices":[{"delta":{},"finish_reason":"stop"}],
                    "usage":{"prompt_tokens":34400,"completion_tokens":42,"total_tokens":34442}
                })),
                "data: [DONE]\n\n",
            ]);
        }
        Response::json(404, &json!({"error": "unexpected"}))
    })
    .await;

    let settings = fixture.settings(&mock.url, "deepseek", "deepseek-flash");

    // Step A: Run a real Awake turn; it must dynamically fetch `/models` first.
    let report = agent::run_prompt(
        &settings,
        Mode::Awake,
        &settings.sessions,
        "prod-regression",
        "Check context capacity",
        false,
        RunOptions::awake(),
    )
    .await
    .unwrap();
    assert_eq!(report.reply, "Flash reply OK");
    assert_eq!(
        report.compactions, 0,
        "34,400 tokens must NOT trigger compaction against 786,432 dynamic window"
    );
    assert_eq!(mock.count("/models"), 1);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);

    // Step B: Verify resolved capabilities came from `Provider`, NOT `Builtin` or `Fallback`.
    let caps = models::resolve_capabilities_offline(
        &settings,
        "deepseek",
        "deepseek-flash",
        true,
        now_ms(),
    );
    assert_eq!(caps.context_window_tokens, dynamic_window);
    assert_eq!(caps.window_source, ContextWindowSource::Provider);
    assert_eq!(caps.max_output_tokens, Some(393_216));
    assert_eq!(caps.image_support, ImageSupport::Supported);
    assert_eq!(caps.display_name.as_deref(), Some("DeepSeek-V4.1-Flash"));
    // Output reserve MUST be practical headroom (~16K), NEVER the full 393,216 max_output_tokens!
    assert!(
        caps.output_reserve_tokens <= 16_384,
        "must not reserve full max_output_tokens as fixed per-request budget: {}",
        caps.output_reserve_tokens
    );
    assert!(caps.usable_input_tokens() > 750_000);

    // Step C: A second turn within 24h TTL uses the fresh cache with ZERO extra `/models` requests.
    let report2 = agent::run_prompt(
        &settings,
        Mode::Awake,
        &settings.sessions,
        "prod-regression",
        "Follow up message",
        false,
        RunOptions::awake(),
    )
    .await
    .unwrap();
    assert_eq!(report2.compactions, 0);
    assert_eq!(
        mock.count("/models"),
        1,
        "fresh cache must avoid redundant /models calls"
    );

    // Step D: Verify cache file on disk never leaks the API key.
    let cache_text =
        std::fs::read_to_string(models::cache_path(&settings.home, "deepseek")).unwrap();
    assert!(!cache_text.contains("test-key"));
    assert!(cache_text.contains("deepseek-flash"));
}

// ---------------------------------------------------------------------------
// 2. OpenAI Codex subscription catalog: headers, client_version, 401 refresh, ETag 304
// ---------------------------------------------------------------------------

#[tokio::test]
async fn openai_codex_dynamic_discovery_handles_auth_refresh_etag_and_distinct_windows() {
    let fixture = Fixture::new();
    let creds = fixture.path("creds");
    let far_future = (now_ms() / 1000) + 7200;
    write_openai_cred(&creds, "acct-alpha-1", far_future, "rt-initial");

    let first_401 = Arc::new(AtomicBool::new(true));
    let first_401_srv = first_401.clone();

    let mock = MockServer::start_raw(move |req| {
        if req.method == "POST" && req.path == "/oauth/token" {
            return Response::json(
                200,
                &json!({
                    "access_token": fake_jwt("acct-alpha-1", far_future + 3600),
                    "refresh_token": "rt-rotated",
                    "expires_in": 3600
                }),
            );
        }
        if req.method == "GET" && req.path.starts_with("/codex/models?") {
            assert!(
                req.path.contains("client_version="),
                "Codex models request must pass client_version: {}",
                req.path
            );
            assert_eq!(
                req.headers.get("chatgpt-account-id").map(String::as_str),
                Some("acct-alpha-1")
            );
            assert_eq!(
                req.headers.get("originator").map(String::as_str),
                Some("pi")
            );
            // First request returns 401 to verify single OAuth refresh + retry!
            if first_401_srv.swap(false, Ordering::SeqCst) {
                return Response::json(401, &json!({"error": {"message": "expired"}}));
            }
            if req.headers.get("if-none-match").map(String::as_str) == Some("W/\"codex-v1\"") {
                return Response::text(304, "application/json", "");
            }
            return Response::json(200, &openai_codex_catalog_json())
                .with_header("etag", "W/\"codex-v1\"");
        }
        Response::json(404, &json!({"error": "unexpected"}))
    })
    .await;

    let mut settings = fixture.settings(&mock.url, "openai", "gpt-6.2-sol");
    settings.credentials_dir = Some(creds.clone());

    let view = models::refresh_provider(&settings, "openai", true)
        .await
        .unwrap();
    assert!(view.refreshed);
    assert_eq!(view.models.len(), 4);
    assert_eq!(mock.count("/oauth/token"), 1);
    assert_eq!(mock.count("/codex/models"), 2);

    // Distinct context windows & effective windows for different models on the same channel!
    let sol =
        models::resolve_capabilities_offline(&settings, "openai", "gpt-6.2-sol", true, now_ms());
    assert_eq!(sol.context_window_tokens, 500_000);
    assert_eq!(sol.effective_context_window_tokens, Some(475_000));
    assert_eq!(sol.max_output_tokens, None); // Provider omitted it -> stays None!
    assert_eq!(sol.window_source, ContextWindowSource::Provider);
    assert_eq!(sol.tool_calling, CapabilityState::Supported);
    assert_eq!(sol.image_support, ImageSupport::Supported);
    assert_eq!(sol.default_reasoning_effort.as_deref(), Some("low"));
    assert_eq!(sol.availability, ModelAvailability::Available);

    let astra =
        models::resolve_capabilities_offline(&settings, "openai", "gpt-6.2-astra", false, now_ms());
    assert_eq!(astra.context_window_tokens, 272_000);
    assert_eq!(astra.effective_context_window_tokens, None);
    assert_eq!(astra.auto_compact_token_limit, Some(240_000));
    let thresholds = compute_thresholds(&astra, &settings.context);
    assert!(thresholds.trigger_tokens <= 240_000);

    let retired = models::resolve_capabilities_offline(
        &settings,
        "openai",
        "gpt-retired-demo",
        false,
        now_ms(),
    );
    assert_eq!(retired.availability, ModelAvailability::Unavailable);

    // Cache file must never contain OAuth tokens or raw account IDs!
    let raw_cache = std::fs::read_to_string(models::cache_path(&settings.home, "openai")).unwrap();
    assert!(!raw_cache.contains("rt-rotated"));
    assert!(!raw_cache.contains("acct-alpha-1"));

    // Expire cache manually and verify ETag 304 refreshes timestamp without losing models!
    let mut cache_json: Value = serde_json::from_str(&raw_cache).unwrap();
    cache_json["fetched_at_ms"] = json!(1_000_000u64);
    std::fs::write(
        models::cache_path(&settings.home, "openai"),
        serde_json::to_vec_pretty(&cache_json).unwrap(),
    )
    .unwrap();
    assert_eq!(
        models::inspect_provider_offline(&settings, "openai", now_ms()).status,
        CacheStatus::Stale
    );

    let view_304 = models::refresh_provider(&settings, "openai", false)
        .await
        .unwrap();
    assert!(view_304.refreshed);
    assert_eq!(view_304.models.len(), 4);
    assert_eq!(
        models::inspect_provider_offline(&settings, "openai", now_ms()).status,
        CacheStatus::Fresh
    );
}

// ---------------------------------------------------------------------------
// 3. Cache errors (401/429/500), stale preservation, backoff, corruption & scope changes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cache_preserves_valid_data_on_http_errors_recovers_corruption_and_isolates_scopes() {
    let fixture = Fixture::new();
    let mode = Arc::new(AtomicUsize::new(200));
    let mode_srv = mode.clone();

    let mock = MockServer::start_raw(move |req| {
        if req.method == "GET" && req.path == "/models" {
            return match mode_srv.load(Ordering::SeqCst) {
                200 => Response::json(200, &deepseek_catalog_json(1_048_576)),
                401 => Response::json(401, &json!({"error": {"message": "invalid api key"}})),
                429 => Response::json(429, &json!({"error": {"message": "rate limit exceeded"}})),
                500 => Response::json(500, &json!({"error": {"message": "upstream failure"}})),
                _ => Response::json(503, &json!({"error": {"message": "down"}})),
            };
        }
        Response::json(404, &json!({}))
    })
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-future-2m");
    // Initial fetch populates cache with brand-new unknown model `deepseek-future-2m` (2 Mi tokens).
    let ok_view = models::refresh_provider(&settings, "deepseek", true)
        .await
        .unwrap();
    assert_eq!(ok_view.models.len(), 3);
    let fresh_caps = models::resolve_capabilities_offline(
        &settings,
        "deepseek",
        "deepseek-future-2m",
        true,
        now_ms(),
    );
    assert_eq!(fresh_caps.context_window_tokens, 2_097_152);
    assert_eq!(fresh_caps.window_source, ContextWindowSource::Provider);

    // Expire cache -> offline/stale resolution reports `Cached` (still 2,097,152!).
    let path = models::cache_path(&settings.home, "deepseek");
    let mut cache_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    cache_json["fetched_at_ms"] = json!(1_000u64);
    std::fs::write(&path, serde_json::to_vec_pretty(&cache_json).unwrap()).unwrap();

    let stale_caps = models::resolve_capabilities_offline(
        &settings,
        "deepseek",
        "deepseek-future-2m",
        true,
        now_ms(),
    );
    assert_eq!(stale_caps.context_window_tokens, 2_097_152);
    assert_eq!(stale_caps.window_source, ContextWindowSource::Cached);

    // Test 401, 429, 500: none may overwrite valid cached models!
    for err_code in [401usize, 429, 500] {
        mode.store(err_code, Ordering::SeqCst);
        assert!(
            models::refresh_provider(&settings, "deepseek", true)
                .await
                .is_err()
        );
        let after_err = models::resolve_capabilities_offline(
            &settings,
            "deepseek",
            "deepseek-future-2m",
            true,
            now_ms(),
        );
        assert_eq!(
            after_err.context_window_tokens, 2_097_152,
            "HTTP {err_code} must preserve valid cached models"
        );
        assert_eq!(after_err.window_source, ContextWindowSource::Cached);
    }

    // Backoff cooldown prevents high-frequency automatic retries immediately after failures.
    let hits_before = mock.count("/models");
    let auto_view = models::refresh_provider(&settings, "deepseek", false)
        .await
        .unwrap();
    assert!(!auto_view.refreshed);
    assert_eq!(auto_view.models.len(), 3);
    assert_eq!(
        mock.count("/models"),
        hits_before,
        "automatic refresh must honor failure cooldown backoff"
    );

    // Scope isolation: changing API key or endpoint marks cache as ScopeMismatch!
    settings.deepseek_key = Some("another-account-key".to_owned());
    assert_eq!(
        models::inspect_provider_offline(&settings, "deepseek", now_ms()).status,
        CacheStatus::ScopeMismatch
    );
    // Changing back restores match; changing endpoint also triggers ScopeMismatch.
    settings.deepseek_key = Some("test-key".to_owned());
    let old_base = settings.deepseek_base.clone();
    settings.deepseek_base = "https://other.deepseek.example".to_owned();
    assert_eq!(
        models::inspect_provider_offline(&settings, "deepseek", now_ms()).status,
        CacheStatus::ScopeMismatch
    );
    settings.deepseek_base = old_base;

    // Corruption detection & automatic rebuild on next successful refresh!
    std::fs::write(&path, b"{not valid json!!!").unwrap();
    assert!(matches!(
        models::inspect_provider_offline(&settings, "deepseek", now_ms()).status,
        CacheStatus::Corrupted(_)
    ));
    mode.store(200, Ordering::SeqCst);
    let rebuilt = models::refresh_provider(&settings, "deepseek", false)
        .await
        .unwrap();
    assert!(rebuilt.refreshed);
    assert_eq!(rebuilt.models.len(), 3);
    assert_eq!(
        models::inspect_provider_offline(&settings, "deepseek", now_ms()).status,
        CacheStatus::Fresh
    );
}

// ---------------------------------------------------------------------------
// 4. Overrides, legacy v0.6.0 scoping, and distinct Awake / Dreaming / Compaction models
// ---------------------------------------------------------------------------

#[tokio::test]
async fn awake_dreaming_and_compaction_resolve_independently_and_segment_when_compaction_model_is_smaller()
 {
    let fixture = Fixture::new();
    let creds = fixture.path("creds");
    write_openai_cred(&creds, "acct-multi", (now_ms() / 1000) + 7200, "rt-multi");

    let compact_calls = Arc::new(AtomicUsize::new(0));
    let compact_calls_srv = compact_calls.clone();

    let mock = MockServer::start_raw(move |req| {
        if req.method == "GET" && req.path == "/models" {
            return Response::json(
                200,
                &json!({
                    "object": "list",
                    "data": [
                        {
                            "id": "deepseek-flash",
                            "object": "model",
                            "owned_by": "deepseek",
                            "name": "DeepSeek-V4.1-Flash",
                            "context_window": 1048576,
                            "max_output_tokens": 393216,
                            "input_modalities": ["text", "image"]
                        },
                        {
                            "id": "deepseek-tiny-compactor",
                            "object": "model",
                            "owned_by": "deepseek",
                            "name": "Tiny Compactor",
                            "context_window": 6000,
                            "max_output_tokens": 1024,
                            "input_modalities": ["text"]
                        }
                    ]
                }),
            );
        }
        if req.method == "GET" && req.path.starts_with("/codex/models?") {
            return Response::json(200, &openai_codex_catalog_json());
        }
        if req.method == "POST" && req.path == "/chat/completions" {
            let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            if body["model"] == "deepseek-tiny-compactor" {
                let n = compact_calls_srv.fetch_add(1, Ordering::SeqCst) + 1;
                return sse_text(&format!("## Compaction Summary\nMerged chunk {n} facts."));
            }
            return sse_text("Awake answer");
        }
        Response::json(404, &json!({}))
    })
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-flash");
    settings.credentials_dir = Some(creds);
    // Legacy v0.6.0 global numeric override set for Awake (e.g. user worked around v0.6.0).
    settings.context.window_tokens = Some(1_048_576);
    // Dreaming uses OpenAI `gpt-6.2-sol` (500K, effective 475K) — MUST NOT inherit 1,048,576!
    settings.dream.provider = Some("openai".to_owned());
    settings.dream.model = Some("gpt-6.2-sol".to_owned());
    // Compaction uses a much smaller DeepSeek model (6,000 tokens) — MUST NOT inherit 1,048,576!
    settings.context.compaction.provider = Some("deepseek".to_owned());
    settings.context.compaction.model = Some("deepseek-tiny-compactor".to_owned());

    let awake_caps =
        models::resolve_capabilities_async(&settings, "deepseek", "deepseek-flash", true).await;
    let dream_caps =
        models::resolve_capabilities_async(&settings, "openai", "gpt-6.2-sol", false).await;
    let comp_caps =
        models::resolve_capabilities_async(&settings, "deepseek", "deepseek-tiny-compactor", false)
            .await;

    assert_eq!(awake_caps.context_window_tokens, 1_048_576);
    assert_eq!(awake_caps.window_source, ContextWindowSource::Configured);

    assert_eq!(dream_caps.context_window_tokens, 500_000);
    assert_eq!(dream_caps.effective_context_window_tokens, Some(475_000));
    assert_eq!(dream_caps.window_source, ContextWindowSource::Provider);

    assert_eq!(comp_caps.context_window_tokens, 6_000);
    assert_eq!(comp_caps.window_source, ContextWindowSource::Provider);

    // Now test per-model override precedence over legacy global override!
    let cfg_with_override = Config::parse_text(
        Path::new("config.toml"),
        r#"
provider = "deepseek"
model = "deepseek-flash"

[context]
window_tokens = 1048576

[models]
cache_ttl_secs = 43200

[models.deepseek."deepseek-flash"]
context_window = 524288
max_output_tokens = 65536

[models.openai."gpt-6.2-sol"]
context_window = 600000
effective_context_window = 550000
"#,
    )
    .unwrap();
    assert_eq!(cfg_with_override.models.cache_ttl_secs, 43_200);
    let mut s2 = agent::Settings::from_config(&cfg_with_override);
    s2.home = settings.home.clone();
    s2.deepseek_base = mock.url.clone();
    s2.openai_base = mock.url.clone();
    s2.deepseek_key = Some("test-key".to_owned());
    let overridden_flash =
        models::resolve_capabilities_offline(&s2, "deepseek", "deepseek-flash", true, now_ms());
    assert_eq!(overridden_flash.context_window_tokens, 524_288);
    assert_eq!(overridden_flash.max_output_tokens, Some(65_536));
    assert_eq!(
        overridden_flash.window_source,
        ContextWindowSource::Configured
    );
    let overridden_sol =
        models::resolve_capabilities_offline(&s2, "openai", "gpt-6.2-sol", false, now_ms());
    assert_eq!(overridden_sol.context_window_tokens, 600_000);
    assert_eq!(
        overridden_sol.effective_context_window_tokens,
        Some(550_000)
    );

    // Verify segmented compaction when Compaction model (6K) is much smaller than Awake transcript!
    agent::prepare(&settings).unwrap();
    let store = nico_agents::session::Session::open(&settings.sessions, "seg-compact").unwrap();
    for i in 0..8 {
        let big_cjk = format!(
            "第{i}轮讨论内容：{}",
            "中文长文本记录测试数据。".repeat(500)
        );
        store
            .append_message(&json!({"role": "user", "content": big_cjk}), None)
            .unwrap();
        store
            .append_message(
                &json!({"role": "assistant", "content": format!("收到第{i}轮内容，继续推进。")}),
                None,
            )
            .unwrap();
    }
    drop(store);

    let outcome = nico_agents::compaction::compact_session_manual(
        &settings,
        &settings.sessions,
        "seg-compact",
    )
    .await
    .unwrap();
    assert!(outcome.compacted_messages > 0);
    assert_eq!(outcome.record.model, "deepseek-tiny-compactor");
    assert!(
        compact_calls.load(Ordering::SeqCst) >= 2,
        "6K compaction model must segment large transcript into multiple chunks (got {})",
        compact_calls.load(Ordering::SeqCst)
    );
}

// ---------------------------------------------------------------------------
// 5. CLI (`nico models`, `nico status`, offline `nico doctor`, model switch, 4 languages)
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_models_status_doctor_model_switch_and_four_languages() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mock = MockServer::start_raw(|req| {
        if req.method == "GET" && req.path == "/models" {
            return Response::json(200, &deepseek_catalog_json(1_048_576));
        }
        Response::json(404, &json!({}))
    })
    .await;

    // Prepare config and private key in isolated XDG tree.
    let cfg_dir = root.join("config/nico-agents");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let ws = root.join("data/nico-agents/workspace");
    let state_dir = root.join("state/nico");
    std::fs::write(
        cfg_dir.join("config.toml"),
        format!(
            "provider = \"deepseek\"\nmodel = \"deepseek-flash\"\nworkspace = \"{}\"\nhome = \"{}\"\ndeepseek_base = \"{}\"\n",
            ws.display(),
            state_dir.display(),
            mock.url
        ),
    )
    .unwrap();
    let cred_dir = root.join("data/nico-agents/credentials");
    std::fs::create_dir_all(&cred_dir).unwrap();
    std::fs::write(cred_dir.join("deepseek.key"), "sk-cli-test-key").unwrap();

    // 1. Offline `nico status` and offline `nico doctor` MUST NOT trigger network calls!
    let status_before = nico_cmd(root).args(["status", "--json"]).output().unwrap();
    let status_json: Value = serde_json::from_slice(&status_before.stdout).unwrap();
    assert_eq!(status_json["context"]["window_source"], "builtin");
    assert_eq!(
        mock.count("/models"),
        0,
        "offline `nico status` must not block on network model discovery"
    );

    let doctor_before = nico_cmd(root).args(["doctor", "--json"]).output().unwrap();
    let doctor_json: Value = serde_json::from_slice(&doctor_before.stdout).unwrap();
    assert_eq!(
        mock.count("/models"),
        0,
        "offline `nico doctor` must not block on network model discovery"
    );
    assert!(
        doctor_json["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["check"] == "Model catalog" && c["level"] == "warn"),
        "doctor should report missing model catalog cache before first refresh"
    );

    // 2. `nico models --refresh --provider deepseek --json` fetches live catalog and saves cache!
    let models_out = nico_cmd(root)
        .args(["models", "--refresh", "--provider", "deepseek", "--json"])
        .output()
        .unwrap();
    assert!(
        models_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&models_out.stderr)
    );
    let models_json: Value = serde_json::from_slice(&models_out.stdout).unwrap();
    assert_eq!(models_json["active"]["awake"]["model"], "deepseek-flash");
    assert_eq!(
        models_json["active"]["awake"]["context_window_tokens"],
        1_048_576
    );
    assert_eq!(models_json["active"]["awake"]["window_source"], "provider");
    assert_eq!(models_json["providers"][0]["refreshed"], true);
    assert_eq!(
        models_json["providers"][0]["models"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // 3. Offline `nico status` now reports `provider` source and 1,048,576 tokens with ZERO network!
    let hits_after_refresh = mock.count("/models");
    let status_after = nico_cmd(root).args(["status", "--json"]).output().unwrap();
    let status_after_json: Value = serde_json::from_slice(&status_after.stdout).unwrap();
    assert_eq!(status_after_json["context"]["window_tokens"], 1_048_576);
    assert_eq!(status_after_json["context"]["window_source"], "provider");
    assert_eq!(mock.count("/models"), hits_after_refresh);

    // 4. Test legacy v0.6.0 manual override `context.window_tokens = 1048576`:
    // `nico doctor` preserves it (never deletes) and advises restoring `auto`.
    let set_out = nico_cmd(root)
        .args(["config", "set", "context.window_tokens", "1048576"])
        .output()
        .unwrap();
    assert!(set_out.status.success());
    let doc_override = nico_cmd(root).args(["doctor", "--json"]).output().unwrap();
    let doc_override_json: Value = serde_json::from_slice(&doc_override.stdout).unwrap();
    assert!(
        doc_override_json["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["check"] == "Window override"
                && c["advice"]
                    .as_str()
                    .is_some_and(|a| a.contains("window_tokens auto"))),
        "doctor should advise restoring `context.window_tokens auto`"
    );

    // Restore `auto` and switch model to `deepseek-future-2m`: capabilities re-resolve dynamically!
    assert!(
        nico_cmd(root)
            .args(["config", "set", "context.window_tokens", "auto"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        nico_cmd(root)
            .args(["config", "set", "model", "deepseek-future-2m"])
            .status()
            .unwrap()
            .success()
    );
    let status_switched = nico_cmd(root).args(["status", "--json"]).output().unwrap();
    let switched_json: Value = serde_json::from_slice(&status_switched.stdout).unwrap();
    assert_eq!(switched_json["model"], "deepseek-future-2m");
    assert_eq!(switched_json["context"]["window_tokens"], 2_097_152);
    assert_eq!(switched_json["context"]["window_source"], "provider");

    // 5. Verify `nico models` human output renders cleanly across all 4 supported languages.
    for lang in ["en", "zh-CN", "zh-TW", "ja"] {
        let out = nico_cmd(root)
            .args(["--lang", lang, "models"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "nico models failed for lang {lang}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("deepseek-flash"));
        assert!(text.contains("deepseek-future-2m"));
    }
}

// ---------------------------------------------------------------------------
// 6. Onboarding dynamic model picker selection helper
// ---------------------------------------------------------------------------

#[test]
fn onboarding_picker_lists_available_models_capabilities_and_preserves_hidden_active_model() {
    let entries =
        models::parse_openai_catalog(&serde_json::to_vec(&openai_codex_catalog_json()).unwrap())
            .unwrap();

    // Default picker hides `visibility = hide` and `supported_in_api = false` models.
    let picker = setup::picker_candidates(&entries, "gpt-6.2-sol");
    let ids: Vec<&str> = picker.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, vec!["gpt-6.2-sol", "gpt-6.2-astra"]);
    assert!(picker[0].1.contains("500K ctx"));
    assert!(picker[0].1.contains("image"));
    assert!(picker[0].1.contains("effort:"));

    // If user already configured a hidden model, picker retains it as selectable.
    let picker_with_hidden = setup::picker_candidates(&entries, "codex-hidden-review");
    let ids2: Vec<&str> = picker_with_hidden
        .iter()
        .map(|(id, _)| id.as_str())
        .collect();
    assert!(ids2.contains(&"codex-hidden-review"));
    assert!(!ids2.contains(&"gpt-retired-demo"));

    // Verify cache format version constant stays stable.
    let empty_cache = ProviderCatalogCache {
        version: CACHE_FORMAT_VERSION,
        provider: "openai".to_owned(),
        endpoint: "https://chatgpt.com/backend-api/codex/models".to_owned(),
        auth_scope: "none".to_owned(),
        source: "provider_api".to_owned(),
        fetched_at_ms: 0,
        etag: None,
        last_refresh_attempt_ms: 0,
        consecutive_failures: 0,
        last_refresh_error: None,
        models: Vec::new(),
    };
    assert!(!empty_cache.has_valid_models());
}
