//! v0.6.2 — the background model catalog refresher follows the live configuration.
//!
//! The refresher used to freeze the provider list at process start. These tests
//! prove that every cycle re-reads the configuration, resolves Awake / Dreaming /
//! Compaction (including inheritance), refreshes each provider once, and keeps the
//! existing TTL / failure behavior.

mod support;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use nico_agents::{agent::Settings, models};
use serde_json::json;
use std::path::{Path, PathBuf};
use support::{Fixture, MockServer, Response};

fn openai_credentials(dir: &Path) {
    let payload = json!({
        "https://api.openai.com/auth": {"chatgpt_account_id": "acct"},
        "exp": (nico_agents::openai::now_ms() / 1000) + 3600,
        "label": "refresh-test"
    });
    let token = format!(
        "header.{}.signature",
        URL_SAFE_NO_PAD.encode(payload.to_string())
    );
    std::fs::create_dir_all(dir).unwrap();
    let value = json!({
        "access_token": token,
        "refresh_token": "refresh",
        "expires_at": nico_agents::openai::now_ms() + 3_600_000,
    });
    nico_agents::auth::write_private(dir, "openai.json", &serde_json::to_vec(&value).unwrap())
        .unwrap();
}

/// Writes a configuration document and returns its path.
fn write_config(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        format!(
            "home = {home:?}\nworkspace = {ws:?}\nsessions = {sessions:?}\n{body}\n",
            home = dir.join("state").to_string_lossy(),
            ws = dir.join("workspace").to_string_lossy(),
            sessions = dir.join("state/sessions").to_string_lossy(),
        ),
    )
    .unwrap();
    path
}

fn remove_cache(settings: &Settings, provider: &str) {
    let _ = std::fs::remove_file(models::cache_path(&settings.home, provider));
}

fn catalog_mock() -> impl Fn(&support::Request) -> Response + Send + Sync + 'static {
    |request| {
        let path = request.path.split('?').next().unwrap_or("");
        match path {
            "/models" => Response::json(
                200,
                &json!({"data": [{"id": "deepseek-test", "context_window": 131072}]}),
            ),
            "/codex/models" => Response::json(
                200,
                &json!({"models": [{"slug": "gpt-test", "visibility": "list", "supported_in_api": true, "context_window": 131072}]}),
            ),
            other => Response::json(200, &json!({"unexpected": other})),
        }
    }
}

#[test]
fn role_providers_resolve_inheritance_and_deduplicate() {
    let fixture = Fixture::new();
    let mut settings = fixture.settings("http://127.0.0.1:9", "deepseek", "deepseek-flash");

    // Everything inherits Awake.
    assert_eq!(models::effective_role_providers(&settings), ["deepseek"]);

    // An explicit override naming the same provider is still one provider.
    settings.dream.provider = Some("deepseek".to_owned());
    settings.context.compaction.provider = Some("deepseek".to_owned());
    assert_eq!(models::effective_role_providers(&settings), ["deepseek"]);

    // Dreaming on the other provider; Compaction inherits the active mode.
    settings.dream.provider = Some("openai".to_owned());
    settings.context.compaction.provider = None;
    assert_eq!(
        models::effective_role_providers(&settings),
        ["deepseek", "openai"]
    );

    // An explicit Compaction provider is added once, not once per mode.
    settings.context.compaction.provider = Some("openai".to_owned());
    assert_eq!(
        models::effective_role_providers(&settings),
        ["deepseek", "openai"]
    );

    // A switched Awake provider leads and is not repeated.
    settings.provider = "openai".to_owned();
    settings.dream.provider = None;
    settings.context.compaction.provider = Some("deepseek".to_owned());
    assert_eq!(
        models::effective_role_providers(&settings),
        ["openai", "deepseek"]
    );
}

/// One test owns the process-global `NICO_CONFIG`: the refresher itself reads the
/// configuration, so the scenarios run sequentially inside it.
#[tokio::test]
async fn refresh_cycle_rereads_configuration_and_refreshes_each_role_provider_once() {
    let fixture = Fixture::new();
    let dir = fixture.dir.path();
    for var in [
        "NICO_PROVIDER",
        "NICO_MODEL",
        "NICO_DREAM_PROVIDER",
        "NICO_DREAM_MODEL",
        "NICO_CONTEXT_COMPACTION_PROVIDER",
        "NICO_CONTEXT_COMPACTION_MODEL",
    ] {
        unsafe { std::env::remove_var(var) };
    }
    let mock = MockServer::start_raw(catalog_mock()).await;
    openai_credentials(&fixture.path("creds"));

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-flash");
    settings.home = dir.join("state");
    settings.workspace = dir.join("workspace");
    settings.sessions = dir.join("state/sessions");

    // Awake DeepSeek + Dreaming OpenAI, Compaction inheriting the active mode.
    let config = write_config(
        dir,
        "provider = \"deepseek\"\nmodel = \"deepseek-flash\"\n[dream]\nprovider = \"openai\"\nmodel = \"gpt-test\"\n",
    );
    unsafe { std::env::set_var("NICO_CONFIG", &config) };
    models::refresh_cycle(&mut settings).await;
    assert_eq!(
        models::effective_role_providers(&settings),
        ["deepseek", "openai"]
    );
    assert_eq!(mock.count("/models"), 1, "{:?}", mock.requests());
    assert_eq!(mock.count("/codex/models"), 1, "{:?}", mock.requests());

    // A second cycle inside the 24h TTL refreshes nothing: existing timing is kept.
    mock.clear();
    models::refresh_cycle(&mut settings).await;
    assert_eq!(mock.count("/models"), 0);
    assert_eq!(mock.count("/codex/models"), 0);

    // The operator switches Awake to OpenAI at runtime; Dreaming/Compaction now
    // inherit it. With expired caches only the provider in use may be refreshed.
    remove_cache(&settings, "deepseek");
    remove_cache(&settings, "openai");
    let config = write_config(dir, "provider = \"openai\"\nmodel = \"gpt-test\"\n");
    unsafe { std::env::set_var("NICO_CONFIG", &config) };
    mock.clear();
    models::refresh_cycle(&mut settings).await;
    assert_eq!(
        models::effective_role_providers(&settings),
        ["openai"],
        "the cycle must follow the live configuration"
    );
    assert_eq!(mock.count("/models"), 0, "{:?}", mock.requests());
    assert_eq!(mock.count("/codex/models"), 1, "{:?}", mock.requests());

    // An independent Compaction provider is part of the next cycle again.
    remove_cache(&settings, "deepseek");
    remove_cache(&settings, "openai");
    let config = write_config(
        dir,
        "provider = \"deepseek\"\nmodel = \"deepseek-flash\"\n[context.compaction]\nprovider = \"openai\"\nmodel = \"gpt-test\"\n",
    );
    unsafe { std::env::set_var("NICO_CONFIG", &config) };
    mock.clear();
    models::refresh_cycle(&mut settings).await;
    assert_eq!(mock.count("/models"), 1, "{:?}", mock.requests());
    assert_eq!(mock.count("/codex/models"), 1, "{:?}", mock.requests());

    // Environment overrides win over the file, exactly as elsewhere.
    remove_cache(&settings, "deepseek");
    remove_cache(&settings, "openai");
    unsafe { std::env::set_var("NICO_PROVIDER", "openai") };
    mock.clear();
    models::refresh_cycle(&mut settings).await;
    unsafe { std::env::remove_var("NICO_PROVIDER") };
    assert_eq!(
        models::effective_role_providers(&settings),
        ["openai"],
        "the refresher must honour the environment override"
    );
    assert_eq!(mock.count("/models"), 0, "{:?}", mock.requests());
    assert_eq!(mock.count("/codex/models"), 1, "{:?}", mock.requests());

    // Without credentials the provider is skipped, never probed anonymously.
    let creds = fixture.path("creds/openai.json");
    let saved = std::fs::read(&creds).unwrap();
    std::fs::remove_file(&creds).unwrap();
    remove_cache(&settings, "openai");
    mock.clear();
    models::refresh_cycle(&mut settings).await;
    assert_eq!(mock.count("/codex/models"), 0, "{:?}", mock.requests());
    nico_agents::auth::write_private(&fixture.path("creds"), "openai.json", &saved).unwrap();

    // A provider failure is recorded and its cooldown respected by the next cycle.
    let failing = MockServer::start_raw(|request| {
        let path = request.path.split('?').next().unwrap_or("");
        if path == "/codex/models" {
            Response::json(500, &json!({"error": "temporary"}))
        } else {
            Response::json(200, &json!({"data": []}))
        }
    })
    .await;
    settings.openai_base = failing.url.clone();
    remove_cache(&settings, "openai");
    models::refresh_cycle(&mut settings).await;
    assert_eq!(
        failing.count("/codex/models"),
        1,
        "{:?}",
        failing.requests()
    );
    models::refresh_cycle(&mut settings).await;
    assert_eq!(
        failing.count("/codex/models"),
        1,
        "failure cooldown was ignored: {:?}",
        failing.requests()
    );

    unsafe { std::env::remove_var("NICO_CONFIG") };
}
