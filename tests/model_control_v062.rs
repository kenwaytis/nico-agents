//! v0.6.2 — model selection, reasoning control and the request bodies they produce.
//!
//! These tests assert what actually leaves the process: the exact JSON sent to
//! DeepSeek Chat Completions and to the OpenAI Codex backend, the configuration
//! written by `nico model` / `nico effort`, and that runtime commands never call
//! a model or touch a session.

mod support;

use nico_agents::{
    agent::{self, Settings, run_turn},
    config::{ContextConfig, DreamConfig, ModelsConfig, SkillsConfig},
    ilink, modelctl,
    models::{self, CatalogModelEntry, ProviderCatalogCache},
    runtime::{Activity, now_ms},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use support::{Fixture, MockServer, Response, body};

// ---------------------------------------------------------------------------
// Catalog fixtures
// ---------------------------------------------------------------------------

fn deepseek_entry(id: &str, levels: Option<&[&str]>, default: Option<&str>) -> Value {
    let mut entry = json!({
        "id": id,
        "name": format!("Display {id}"),
        "context_window": 1_048_576,
        "max_output_tokens": 393_216,
        "input_modalities": ["text", "image"],
        "output_modalities": ["text"],
    });
    if let Some(levels) = levels {
        entry["effort"] = json!({
            "supported_levels": levels,
            "default_level": default,
        });
    }
    entry
}

fn openai_entry(id: &str, levels: &[&str], default: &str) -> Value {
    json!({
        "slug": id,
        "display_name": format!("Display {id}"),
        "visibility": "list",
        "supported_in_api": true,
        "context_window": 500_000,
        "default_reasoning_level": default,
        "supported_reasoning_levels": levels.iter().map(|l| json!({"effort": l, "description": ""})).collect::<Vec<_>>(),
        "input_modalities": ["text"],
    })
}

fn catalog(provider: &str, entries: Vec<Value>) -> Vec<CatalogModelEntry> {
    let payload = if provider == "openai" {
        json!({"models": entries})
    } else {
        json!({"data": entries})
    };
    let bytes = serde_json::to_vec(&payload).unwrap();
    match provider {
        "openai" => models::parse_openai_catalog(&bytes).unwrap(),
        _ => models::parse_deepseek_catalog(&bytes).unwrap(),
    }
}

/// Writes a fresh, account-scoped catalog cache the runtime will trust.
fn write_catalog(settings: &Settings, provider: &str, entries: Vec<CatalogModelEntry>) {
    models::save_cache(
        &settings.home,
        &ProviderCatalogCache {
            version: models::CACHE_FORMAT_VERSION,
            provider: provider.to_owned(),
            endpoint: models::catalog_endpoint(settings, provider),
            auth_scope: models::auth_scope_fingerprint(settings, provider),
            source: "provider_api".to_owned(),
            fetched_at_ms: now_ms(),
            etag: None,
            last_refresh_attempt_ms: now_ms(),
            consecutive_failures: 0,
            last_refresh_error: None,
            models: entries,
        },
    )
    .unwrap();
}

/// A DeepSeek workspace with a catalog listing exactly `entries`.
async fn deepseek_fixture(
    entries: Vec<Value>,
) -> (Fixture, Settings, MockServer, Arc<Mutex<Vec<Value>>>) {
    let fixture = Fixture::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mock = {
        let seen = seen.clone();
        MockServer::start(move |request| {
            if request.path.starts_with("/chat/completions") {
                seen.lock().unwrap().push(body(request));
                support::sse_text("ok")
            } else {
                Response::json(
                    404,
                    &json!({"error": {"message": "no catalog in this test"}}),
                )
            }
        })
        .await
    };
    let settings = fixture.settings(&mock.url, "deepseek", "deepseek-flash");
    write_catalog(&settings, "deepseek", catalog("deepseek", entries));
    agent::prepare(&settings).unwrap();
    (fixture, settings, mock, seen)
}

fn chat_requests(seen: &Arc<Mutex<Vec<Value>>>) -> Vec<Value> {
    seen.lock().unwrap().clone()
}

fn session_text(settings: &Settings, id: &str) -> String {
    std::fs::read_to_string(settings.sessions.join(format!("{id}.jsonl"))).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// DeepSeek request bodies
// ---------------------------------------------------------------------------

#[tokio::test]
async fn deepseek_explicit_effort_sends_thinking_and_reasoning_effort() {
    let (_fixture, mut settings, _mock, seen) = deepseek_fixture(vec![deepseek_entry(
        "deepseek-flash",
        Some(&["low", "high", "max"]),
        Some("high"),
    )])
    .await;
    settings.effort = "high".to_owned();
    let reply = run_turn(&settings, "ds-high", "hi", false).await.unwrap();
    assert_eq!(reply, "ok");
    let requests = chat_requests(&seen);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["thinking"], json!({"type": "enabled"}));
    assert_eq!(requests[0]["reasoning_effort"], "high");
    // The session records the wire value that was used, not the raw configuration.
    assert!(session_text(&settings, "ds-high").contains("\"_effort\":\"high\""));
}

#[tokio::test]
async fn deepseek_auto_leaves_the_provider_default_alone() {
    let (_fixture, mut settings, _mock, seen) = deepseek_fixture(vec![deepseek_entry(
        "deepseek-flash",
        Some(&["low", "high", "max"]),
        Some("high"),
    )])
    .await;
    settings.effort = "auto".to_owned();
    run_turn(&settings, "ds-auto", "hi", false).await.unwrap();
    let requests = chat_requests(&seen);
    assert!(requests[0].get("thinking").is_none(), "{:?}", requests[0]);
    assert!(requests[0].get("reasoning_effort").is_none());
    assert!(session_text(&settings, "ds-auto").contains("\"_effort\":\"auto\""));
}

#[tokio::test]
async fn deepseek_none_disables_thinking_and_drops_reasoning_history() {
    let (_fixture, mut settings, _mock, seen) = deepseek_fixture(vec![deepseek_entry(
        "deepseek-flash",
        Some(&["low", "high", "max"]),
        Some("high"),
    )])
    .await;
    settings.effort = "none".to_owned();
    // A previous turn produced reasoning under thinking mode.
    let store = nico_agents::session::Session::open(&settings.sessions, "ds-none").unwrap();
    store
        .append(&[
            json!({"role": "user", "content": "earlier"}),
            json!({
                "role": "assistant",
                "content": "answer",
                "reasoning_content": "private chain",
                "_provider": "deepseek",
                "_model": "deepseek-flash",
            }),
        ])
        .unwrap();
    drop(store);
    run_turn(&settings, "ds-none", "hi", false).await.unwrap();
    let request = chat_requests(&seen)[0].clone();
    assert_eq!(request["thinking"], json!({"type": "disabled"}));
    assert!(request.get("reasoning_effort").is_none());
    let messages = request["messages"].as_array().unwrap();
    assert!(
        messages
            .iter()
            .all(|m| !m.to_string().contains("private chain")),
        "reasoning from thinking mode must not be replayed into a non-thinking request"
    );
}

#[tokio::test]
async fn deepseek_sends_a_level_the_catalog_lists_even_if_nico_never_heard_of_it() {
    let (_fixture, mut settings, _mock, seen) = deepseek_fixture(vec![deepseek_entry(
        "deepseek-flash",
        Some(&["low", "ultra-2"]),
        Some("low"),
    )])
    .await;
    settings.effort = "ULTRA-2".to_owned();
    run_turn(&settings, "ds-future", "hi", false).await.unwrap();
    let request = chat_requests(&seen)[0].clone();
    assert_eq!(request["thinking"], json!({"type": "enabled"}));
    assert_eq!(request["reasoning_effort"], "ultra-2");
}

#[tokio::test]
async fn deepseek_does_not_send_a_level_the_model_does_not_advertise() {
    let (_fixture, mut settings, _mock, seen) = deepseek_fixture(vec![deepseek_entry(
        "deepseek-flash",
        Some(&["low", "high"]),
        Some("high"),
    )])
    .await;
    settings.effort = "max".to_owned();
    run_turn(&settings, "ds-unsupported", "hi", false)
        .await
        .unwrap();
    let request = chat_requests(&seen)[0].clone();
    assert!(request.get("thinking").is_none());
    assert!(request.get("reasoning_effort").is_none());
}

#[tokio::test]
async fn deepseek_thinking_with_tools_passes_reasoning_content_back() {
    let fixture = Fixture::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::new(Mutex::new(0usize));
    let mock = {
        let seen = seen.clone();
        let requests = requests.clone();
        MockServer::start(move |request| {
            if !request.path.starts_with("/chat/completions") {
                return Response::json(404, &json!({"error": {"message": "no catalog"}}));
            }
            seen.lock().unwrap().push(body(request));
            let n = {
                let mut count = requests.lock().unwrap();
                *count += 1;
                *count
            };
            if n == 1 {
                support::sse_tool("call_1", "read", r#"{"path":"AGENTS.md"}"#)
            } else {
                support::sse_text("done")
            }
        })
        .await
    };
    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-flash");
    settings.effort = "high".to_owned();
    write_catalog(
        &settings,
        "deepseek",
        catalog(
            "deepseek",
            vec![deepseek_entry(
                "deepseek-flash",
                Some(&["low", "high", "max"]),
                Some("high"),
            )],
        ),
    );
    agent::prepare(&settings).unwrap();
    // A previous turn from a non-thinking provider left an assistant message without
    // `reasoning_content`; with tools attached the API requires the field.
    let store = nico_agents::session::Session::open(&settings.sessions, "ds-tools").unwrap();
    store
        .append(&[
            json!({"role": "user", "content": "earlier"}),
            json!({"role": "assistant", "content": "plain answer", "_provider": "openai", "_model": "other"}),
        ])
        .unwrap();
    drop(store);
    let reply = run_turn(&settings, "ds-tools", "read it", false)
        .await
        .unwrap();
    assert_eq!(reply, "done");
    let captured = seen.lock().unwrap().clone();
    assert!(captured.len() >= 2, "{captured:?}");
    let second = &captured[1];
    let assistant = second["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "assistant" && m["content"] == "plain answer")
        .expect("assistant history present");
    assert_eq!(assistant["reasoning_content"], "");
    // The tool result routed back under the same provider is still present.
    assert!(second.to_string().contains("call_1"));
    drop(fixture);
}

#[tokio::test]
async fn legacy_deepseek_ids_receive_no_effort_fields() {
    let fixture = Fixture::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mock = {
        let seen = seen.clone();
        MockServer::start(move |request| {
            if request.path.starts_with("/chat/completions") {
                seen.lock().unwrap().push(body(request));
                support::sse_text("ok")
            } else {
                Response::json(404, &json!({"error": {"message": "no catalog"}}))
            }
        })
        .await
    };
    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    settings.effort = "medium".to_owned();
    agent::prepare(&settings).unwrap();
    run_turn(&settings, "ds-legacy", "hi", false).await.unwrap();
    let request = chat_requests(&seen)[0].clone();
    assert!(request.get("thinking").is_none(), "{request}");
    assert!(request.get("reasoning_effort").is_none());
}

#[tokio::test]
async fn interrupted_tool_calls_are_closed_for_the_request_that_follows_a_switch() {
    // The operator switched model to get unstuck after a crash left an unfinished
    // tool call; the stored session keeps its raw history, the request is completed.
    let (_fixture, mut settings, _mock, seen) = deepseek_fixture(vec![deepseek_entry(
        "deepseek-future",
        Some(&["low", "high"]),
        Some("high"),
    )])
    .await;
    settings.model = "deepseek-future".to_owned();
    let store = nico_agents::session::Session::open(&settings.sessions, "ds-interrupted").unwrap();
    store
        .append(&[
            json!({"role": "user", "content": "go"}),
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{"id": "call_9", "type": "function", "function": {"name": "bash", "arguments": "{}"}}],
                "_provider": "deepseek",
                "_model": "deepseek-future",
            }),
        ])
        .unwrap();
    drop(store);
    run_turn(&settings, "ds-interrupted", "continue", false)
        .await
        .unwrap();
    let request = chat_requests(&seen)[0].clone();
    let synthetic = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool" && m["tool_call_id"] == "call_9")
        .expect("synthetic tool result for the unfinished call");
    assert!(
        synthetic["content"]
            .as_str()
            .unwrap()
            .contains("unavailable")
    );
    // The session history itself is untouched.
    assert!(!session_text(&settings, "ds-interrupted").contains("not recorded"));
}

// ---------------------------------------------------------------------------
// OpenAI request bodies
// ---------------------------------------------------------------------------

fn openai_credentials(dir: &Path) {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let payload = json!({
        "https://api.openai.com/auth": {"chatgpt_account_id": "acct"},
        "exp": (nico_agents::openai::now_ms() / 1000) + 3600,
        "label": "test"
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

fn codex_stream(text: &str) -> Response {
    Response::sse(&[
        &support::sse_data(
            &json!({"type":"response.output_text.delta","output_index":0,"delta":text}),
        ),
        &support::sse_data(
            &json!({"type":"response.completed","response":{"status":"completed","output":[]}}),
        ),
    ])
}

async fn openai_fixture(
    entries: Vec<Value>,
) -> (Fixture, Settings, MockServer, Arc<Mutex<Vec<Value>>>) {
    let fixture = Fixture::new();
    openai_credentials(&fixture.path("creds"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mock = {
        let seen = seen.clone();
        MockServer::start(move |request| {
            if request.path.starts_with("/codex/responses") {
                seen.lock().unwrap().push(body(request));
                codex_stream("ok")
            } else {
                Response::json(404, &json!({"error": {"message": "no catalog"}}))
            }
        })
        .await
    };
    let settings = fixture.settings(&mock.url, "openai", "gpt-6.2-sol");
    write_catalog(&settings, "openai", catalog("openai", entries));
    agent::prepare(&settings).unwrap();
    (fixture, settings, mock, seen)
}

#[tokio::test]
async fn openai_explicit_effort_uses_reasoning_effort_from_the_codex_catalog() {
    let (_fixture, mut settings, _mock, seen) = openai_fixture(vec![openai_entry(
        "gpt-6.2-sol",
        &["low", "medium", "high"],
        "low",
    )])
    .await;
    settings.effort = "high".to_owned();
    let reply = run_turn(&settings, "oa-high", "hi", false).await.unwrap();
    assert_eq!(reply, "ok");
    let request = chat_requests(&seen)[0].clone();
    assert_eq!(request["reasoning"]["effort"], "high");
    assert_eq!(request["reasoning"]["summary"], "auto");
    assert_eq!(request["model"], "gpt-6.2-sol");
}

#[tokio::test]
async fn openai_auto_omits_the_effort_field() {
    let (_fixture, mut settings, _mock, seen) = openai_fixture(vec![openai_entry(
        "gpt-6.2-sol",
        &["low", "medium", "high"],
        "low",
    )])
    .await;
    settings.effort = "auto".to_owned();
    run_turn(&settings, "oa-auto", "hi", false).await.unwrap();
    let request = chat_requests(&seen)[0].clone();
    assert!(request["reasoning"].get("effort").is_none(), "{request}");
    assert!(!request.to_string().contains("\"effort\":\"auto\""));
}

#[tokio::test]
async fn openai_does_not_send_a_level_the_model_does_not_list() {
    let (_fixture, mut settings, _mock, seen) =
        openai_fixture(vec![openai_entry("gpt-6.2-sol", &["low", "high"], "low")]).await;
    settings.effort = "max".to_owned();
    run_turn(&settings, "oa-unsupported", "hi", false)
        .await
        .unwrap();
    let request = chat_requests(&seen)[0].clone();
    assert!(request["reasoning"].get("effort").is_none(), "{request}");
}

// ---------------------------------------------------------------------------
// Runtime commands over WeChat (and the terminal path they share)
// ---------------------------------------------------------------------------

/// A minimal config file the model/runtime commands can edit.
fn config_file(dir: &Path, extra: &str) -> PathBuf {
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        format!(
            "provider = \"deepseek\"\nmodel = \"deepseek-flash\"\ntimeout_secs = 5\nhome = {home:?}\nworkspace = {ws:?}\nsessions = {sessions:?}\n{extra}\n",
            home = dir.join("state").to_string_lossy(),
            ws = dir.join("workspace").to_string_lossy(),
            sessions = dir.join("state/sessions").to_string_lossy(),
        ),
    )
    .unwrap();
    path
}

/// One test owns the process-global `NICO_CONFIG`: every runtime command scenario
/// runs sequentially inside it so no other test sees a half-written configuration.
#[tokio::test]
async fn runtime_slash_commands_change_configuration_without_a_model_call() {
    let fixture = Fixture::new();
    let dir = fixture.dir.path();
    let config = config_file(dir, "");
    unsafe { std::env::set_var("NICO_CONFIG", &config) };
    for var in [
        "NICO_PROVIDER",
        "NICO_MODEL",
        "NICO_REASONING_EFFORT",
        "NICO_DREAM_MODEL",
        "NICO_CONTEXT_COMPACTION_MODEL",
    ] {
        unsafe { std::env::remove_var(var) };
    }

    let mut settings = fixture.settings("http://127.0.0.1:9", "deepseek", "deepseek-flash");
    settings.home = dir.join("state");
    settings.workspace = dir.join("workspace");
    settings.sessions = dir.join("state/sessions");
    agent::prepare(&settings).unwrap();
    write_catalog(
        &settings,
        "deepseek",
        catalog(
            "deepseek",
            vec![
                deepseek_entry(
                    "deepseek-flash",
                    Some(&["low", "high", "max"]),
                    Some("high"),
                ),
                deepseek_entry("deepseek-v4-pro", Some(&["low", "high"]), Some("low")),
            ],
        ),
    );

    let runtime = modelctl::Runtime::new();
    let reply = runtime
        .handle(&mut settings, "/model")
        .await
        .expect("a runtime command");
    assert!(reply.contains("deepseek/deepseek-flash"), "{reply}");
    assert!(reply.contains("deepseek/deepseek-v4-pro"), "{reply}");
    assert!(reply.contains("1."), "{reply}");

    // A number is bound to the list the operator just saw.
    let reply = runtime.handle(&mut settings, "/model 2").await.unwrap();
    assert!(reply.contains("deepseek-v4-pro"), "{reply}");
    let text = std::fs::read_to_string(&config).unwrap();
    assert!(text.contains("model = \"deepseek-v4-pro\""), "{text}");
    assert!(text.contains("provider = \"deepseek\""), "{text}");

    // The existing effort stays configured and is reported when it no longer applies.
    let reply = runtime.handle(&mut settings, "/effort").await.unwrap();
    assert!(reply.contains("auto"), "{reply}");

    // An unsupported level is refused with the supported list, and nothing is written.
    let before = std::fs::read_to_string(&config).unwrap();
    let reply = runtime.handle(&mut settings, "/effort max").await.unwrap();
    assert!(reply.contains("low, high"), "{reply}");
    assert_eq!(before, std::fs::read_to_string(&config).unwrap());

    let reply = runtime.handle(&mut settings, "/effort high").await.unwrap();
    assert!(reply.contains("high"), "{reply}");
    assert!(
        std::fs::read_to_string(&config)
            .unwrap()
            .contains("reasoning_effort = \"high\"")
    );

    // Out of range and bad numbers never change anything.
    let before = std::fs::read_to_string(&config).unwrap();
    assert!(
        runtime
            .handle(&mut settings, "/model 99")
            .await
            .unwrap()
            .contains("99")
    );
    assert_eq!(before, std::fs::read_to_string(&config).unwrap());

    // A full provider/model target works and keeps the session history untouched.
    let reply = runtime
        .handle(&mut settings, "/model deepseek/deepseek-flash")
        .await
        .unwrap();
    assert!(reply.contains("deepseek/deepseek-flash"), "{reply}");
    assert!(
        !settings.sessions.exists()
            || std::fs::read_dir(&settings.sessions)
                .unwrap()
                .next()
                .is_none()
    );

    // Not a runtime command: the agent gets the text instead.
    assert!(runtime.handle(&mut settings, "hello there").await.is_none());
    assert!(runtime.handle(&mut settings, "/skill foo").await.is_none());

    // `/effort auto` returns to the model's own policy.
    let reply = runtime.handle(&mut settings, "/effort auto").await.unwrap();
    assert!(reply.contains("auto"), "{reply}");
    assert!(
        std::fs::read_to_string(&config)
            .unwrap()
            .contains("reasoning_effort = \"auto\"")
    );

    // The WeChat channel handler uses the same path: a runtime command produces a
    // reply with no model request and no session document.
    let channel_dir = fixture.dir.path().join("channel");
    std::fs::create_dir_all(&channel_dir).unwrap();
    let channel_config = config_file(&channel_dir, "");
    unsafe { std::env::set_var("NICO_CONFIG", &channel_config) };
    let channel_mock =
        MockServer::start_raw(|_| Response::json(500, &json!({"error": "must not be called"})))
            .await;
    let mut channel_settings = fixture.settings(&channel_mock.url, "deepseek", "deepseek-flash");
    channel_settings.home = channel_dir.join("state");
    channel_settings.workspace = channel_dir.join("workspace");
    channel_settings.sessions = channel_dir.join("state/sessions");
    agent::prepare(&channel_settings).unwrap();
    write_catalog(
        &channel_settings,
        "deepseek",
        catalog(
            "deepseek",
            vec![deepseek_entry(
                "deepseek-flash",
                Some(&["low", "high"]),
                Some("high"),
            )],
        ),
    );
    let reply = ilink::handle_message(
        &channel_settings,
        &runtime,
        &Activity::default(),
        "chat",
        "/effort high",
    )
    .await
    .unwrap();
    assert!(reply.contains("high"), "{reply}");
    assert_eq!(channel_mock.count("/chat/completions"), 0);
    assert!(
        !channel_settings.sessions.exists()
            || std::fs::read_dir(&channel_settings.sessions)
                .unwrap()
                .next()
                .is_none(),
        "a runtime command must not create a session document"
    );
    assert!(
        std::fs::read_to_string(&channel_config)
            .unwrap()
            .contains("reasoning_effort = \"high\"")
    );
    unsafe { std::env::remove_var("NICO_CONFIG") };
}

// ---------------------------------------------------------------------------
// CLI: atomic selection, roles, inheritance, environment overrides
// ---------------------------------------------------------------------------

struct Cli {
    dir: tempfile::TempDir,
}

impl Cli {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn config_path(&self) -> PathBuf {
        self.path("config.toml")
    }
    fn config(&self, extra: &str) -> PathBuf {
        config_file(self.dir.path(), extra)
    }
    fn cache(&self, entries: Vec<Value>) {
        let settings = Settings {
            provider: "deepseek".to_owned(),
            model: "deepseek-flash".to_owned(),
            effort: "auto".to_owned(),
            timeout: 5,
            home: self.path("state"),
            workspace: self.path("workspace"),
            sessions: self.path("state/sessions"),
            deepseek_base: "http://127.0.0.1:9".to_owned(),
            openai_base: "http://127.0.0.1:9".to_owned(),
            openai_auth_base: "http://127.0.0.1:9".to_owned(),
            allow_write: true,
            context: ContextConfig::default(),
            models: ModelsConfig::default(),
            dream: DreamConfig::default(),
            skills: SkillsConfig::default(),
            web_enabled: false,
            credentials_dir: None,
            deepseek_key: None,
        };
        write_catalog(&settings, "deepseek", catalog("deepseek", entries));
    }
    fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> (bool, String, String) {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_nico-agents"));
        command
            .args(args)
            .env("NICO_CONFIG", self.config_path())
            .env("XDG_DATA_HOME", self.path("data"))
            .env("HOME", self.dir.path())
            .env_remove("DEEPSEEK_API_KEY")
            .env_remove("NICO_PROVIDER")
            .env_remove("NICO_MODEL")
            .env_remove("NICO_REASONING_EFFORT")
            .env_remove("NICO_DREAM_MODEL")
            .env_remove("NICO_CONTEXT_COMPACTION_MODEL");
        for (name, value) in env {
            command.env(name, value);
        }
        let output = command.output().unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }
    fn run(&self, args: &[&str]) -> (bool, String, String) {
        self.run_with(args, &[])
    }
}

#[test]
fn cli_model_selection_is_atomic_and_reports_roles_and_overrides() {
    let cli = Cli::new();
    cli.config("");
    cli.cache(vec![
        deepseek_entry(
            "deepseek-flash",
            Some(&["low", "high", "max"]),
            Some("high"),
        ),
        deepseek_entry("deepseek-v4-pro", Some(&["low", "high"]), Some("low")),
    ]);

    // A missing target is a usage error, never a panic or a partial write.
    let before = std::fs::read_to_string(cli.config_path()).unwrap();
    let (ok, _, stderr) = cli.run(&["model", "set"]);
    assert!(!ok);
    assert!(stderr.contains("usage"), "{stderr}");
    assert_eq!(before, std::fs::read_to_string(cli.config_path()).unwrap());

    // A known-incompatible explicit level is refused before anything is written.
    let (ok, _, stderr) = cli.run(&["effort", "ultra", "--role", "dream"]);
    assert!(!ok, "{stderr}");
    assert!(stderr.contains("low, high, max"), "{stderr}");
    assert_eq!(before, std::fs::read_to_string(cli.config_path()).unwrap());

    // An invalid role is rejected with the accepted names.
    let (ok, _, stderr) = cli.run(&["model", "--role", "nightly"]);
    assert!(!ok);
    assert!(stderr.contains("awake"), "{stderr}");

    // Model + effort + role are one atomic change.
    let (ok, stdout, stderr) = cli.run(&[
        "model",
        "set",
        "deepseek/deepseek-v4-pro",
        "--effort",
        "high",
        "--role",
        "dream",
    ]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("Dreaming"), "{stdout}");
    let text = std::fs::read_to_string(cli.config_path()).unwrap();
    assert!(text.contains("[dream]"), "{text}");
    assert!(text.contains("provider = \"deepseek\""), "{text}");
    assert!(text.contains("model = \"deepseek-v4-pro\""), "{text}");
    assert!(text.contains("reasoning_effort = \"high\""), "{text}");
    // Awake is untouched: a role change never rewrites the primary configuration.
    assert!(text.contains("model = \"deepseek-flash\""), "{text}");

    // Dreaming can go back to inheriting the Awake model.
    let (ok, stdout, stderr) = cli.run(&["model", "inherit", "--role", "dream"]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("inherits Awake"), "{stdout}");
    let text = std::fs::read_to_string(cli.config_path()).unwrap();
    assert!(!text.contains("deepseek-v4-pro"), "{text}");

    // Awake cannot inherit itself.
    let (ok, _, stderr) = cli.run(&["model", "inherit"]);
    assert!(!ok);
    assert!(stderr.contains("Awake"), "{stderr}");

    // JSON output exposes the resolved state of every role.
    let (ok, stdout, stderr) = cli.run(&["model", "--json"]);
    assert!(ok, "{stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["roles"]["awake"]["provider"], "deepseek");
    assert_eq!(value["roles"]["dreaming"]["model"], "deepseek-flash");
    assert_eq!(
        value["roles"]["awake"]["effort"]["supported"],
        json!(["low", "high", "max", "none"])
    );

    // An environment override is reported as the effective selection, and the file
    // change is not misreported as being in force.
    let (ok, stdout, stderr) = cli.run_with(&["model"], &[("NICO_MODEL", "env-model")]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("NICO_MODEL"), "{stdout}");
    assert!(stdout.contains("env-model"), "{stdout}");

    // `nico models` keeps working as the catalog command.
    let (ok, stdout, stderr) = cli.run(&["models", "--provider", "deepseek"]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("deepseek-flash"), "{stdout}");
}

#[test]
fn cli_effort_accepts_only_what_the_model_lists_and_writes_explicitly() {
    let cli = Cli::new();
    cli.config("");
    cli.cache(vec![deepseek_entry(
        "deepseek-flash",
        Some(&["low", "high", "max"]),
        Some("high"),
    )]);

    let (ok, stdout, stderr) = cli.run(&["effort", "none"]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("none"), "{stdout}");
    assert!(
        std::fs::read_to_string(cli.config_path())
            .unwrap()
            .contains("reasoning_effort = \"none\"")
    );

    let (ok, _, stderr) = cli.run(&["effort", "bogus"]);
    assert!(!ok);
    assert!(stderr.contains("low, high, max"), "{stderr}");

    let (ok, _, stderr) = cli.run(&["effort"]);
    assert!(ok, "{stderr}");
}

// ---------------------------------------------------------------------------
// Recovery and context safety across a model switch
// ---------------------------------------------------------------------------

/// A task keeps the model it started with, even when the operator switched model
/// after the crash: recovered tool results must never be attributed to a provider
/// that did not produce the tool calls.
#[tokio::test]
async fn task_recovery_keeps_the_model_the_task_started_with() {
    let fixture = Fixture::new();
    let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
    let codex_calls = Arc::new(Mutex::new(0usize));
    let mock = {
        let seen = seen.clone();
        let codex_calls = codex_calls.clone();
        MockServer::start(move |request| {
            if request.path.starts_with("/chat/completions") {
                seen.lock().unwrap().push(body(request));
                support::sse_text("resumed")
            } else if request.path.starts_with("/codex/responses") {
                *codex_calls.lock().unwrap() += 1;
                codex_stream("continued")
            } else {
                Response::json(404, &json!({"error": {"message": "no catalog"}}))
            }
        })
        .await
    };
    let settings = fixture.settings(&mock.url, "deepseek", "deepseek-flash");
    write_catalog(
        &settings,
        "deepseek",
        catalog(
            "deepseek",
            vec![deepseek_entry(
                "deepseek-flash",
                Some(&["low", "high", "max"]),
                Some("high"),
            )],
        ),
    );
    agent::prepare(&settings).unwrap();
    std::fs::write(fixture.workspace_file("safe.txt"), "safe content").unwrap();
    let session = "recover-after-switch";
    let store = nico_agents::session::Session::open(&settings.sessions, session).unwrap();
    store
        .append_message(&json!({"role": "user", "content": "Read safe.txt"}), None)
        .unwrap();
    store
        .append_message(
            &json!({
                "role": "assistant",
                "content": "",
                "tool_calls": [{"id": "c_pend", "type": "function", "function": {"name": "read", "arguments": "{\"path\":\"safe.txt\"}"}}],
                "_provider": "deepseek",
                "_model": "deepseek-flash",
            }),
            None,
        )
        .unwrap();
    let mut record = nico_agents::task::TaskRecord::new(
        session,
        "awake",
        "Read safe.txt",
        "deepseek",
        "deepseek-flash",
    );
    record.phase = nico_agents::task::TaskPhase::ExecutingTool;
    record.pending_tools = vec![nico_agents::task::ToolStep {
        call_id: "c_pend".to_owned(),
        name: "read".to_owned(),
        arguments: r#"{"path":"safe.txt"}"#.to_owned(),
        side_effect: nico_agents::task::ToolSideEffect::ReadOnly,
        status: nico_agents::task::ToolCallStatus::Pending,
        started_ms: 0,
        finished_ms: 0,
    }];
    nico_agents::task::save(&settings.home, &record).unwrap();
    drop(store);

    // The configuration changed between the crash and the resume.
    let mut switched = settings.clone();
    switched.provider = "openai".to_owned();
    switched.model = "gpt-6.2-sol".to_owned();
    switched.effort = "max".to_owned();
    openai_credentials(&fixture.path("creds"));
    let report = agent::resume_session_task(
        &switched,
        agent::Mode::Awake,
        &switched.sessions,
        session,
        false,
        agent::RunOptions::awake(),
    )
    .await
    .unwrap();
    assert_eq!(report.reply, "resumed");
    assert_eq!(*codex_calls.lock().unwrap(), 0);
    let requests = chat_requests(&seen);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["model"], "deepseek-flash");
    // The recovered tool result is attributed to the provider that issued the call.
    let text = session_text(&settings, session);
    assert!(text.contains("\"_provider\":\"deepseek\""), "{text}");
    assert!(!text.contains("_provider\":\"openai"), "{text}");

    // A new turn after recovery uses the current configuration, not the pinned one.
    let reply = run_turn(&switched, session, "new question", false)
        .await
        .unwrap();
    assert_eq!(reply, "continued");
    assert_eq!(*codex_calls.lock().unwrap(), 1);
}

/// Switching from a large-context model to a small-context one must compact before
/// the next request instead of sending a history that no longer fits.
#[tokio::test]
async fn switching_to_a_smaller_context_model_compacts_before_the_call() {
    let fixture = Fixture::new();
    let compaction_calls = Arc::new(Mutex::new(0usize));
    let main_models = Arc::new(Mutex::new(Vec::<String>::new()));
    let mock = {
        let compaction_calls = compaction_calls.clone();
        let main_models = main_models.clone();
        MockServer::start(move |request| {
            if !request.path.starts_with("/chat/completions") {
                return Response::json(404, &json!({"error": {"message": "no catalog"}}));
            }
            let parsed = body(request);
            let system = support::system_prompt(request);
            if system.contains("runtime Context Compaction") {
                *compaction_calls.lock().unwrap() += 1;
                return support::sse_text("## Compaction\n- Work in progress.");
            }
            main_models
                .lock()
                .unwrap()
                .push(parsed["model"].as_str().unwrap_or("").to_owned());
            support::sse_text("continued")
        })
        .await
    };
    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-wide");
    write_catalog(
        &settings,
        "deepseek",
        catalog(
            "deepseek",
            vec![
                deepseek_entry("deepseek-wide", None, None),
                deepseek_entry("deepseek-narrow", None, None),
            ]
            .into_iter()
            .map(|mut entry| {
                let small = entry["id"] == "deepseek-narrow";
                entry["context_window"] = json!(if small { 40_960 } else { 1_048_576 });
                entry["max_output_tokens"] = json!(if small { 8_192 } else { 393_216 });
                entry
            })
            .collect::<Vec<_>>(),
        ),
    );
    agent::prepare(&settings).unwrap();
    let session = "shrink-window";
    let store = nico_agents::session::Session::open(&settings.sessions, session).unwrap();
    let filler = "alpha beta gamma delta epsilon zeta eta theta. ".repeat(128);
    for index in 0..10 {
        store
            .append_message(
                &json!({"role": "user", "content": format!("chunk {index}: {filler}")}),
                None,
            )
            .unwrap();
        store
            .append_message(
                &json!({"role": "assistant", "content": format!("noted {index}: {filler}")}),
                None,
            )
            .unwrap();
    }
    drop(store);
    // The operator switched to a much smaller window between turns.
    settings.model = "deepseek-narrow".to_owned();
    let reply = run_turn(&settings, session, "continue", false)
        .await
        .unwrap();
    assert_eq!(reply, "continued");
    assert!(
        *compaction_calls.lock().unwrap() >= 1,
        "a smaller context window must trigger automatic compaction"
    );
    let models = main_models.lock().unwrap().clone();
    assert_eq!(models.last().map(String::as_str), Some("deepseek-narrow"));
    let raw = session_text(&settings, session);
    assert!(raw.contains("\"type\":\"compaction\""), "{raw}");
    // Raw history is preserved next to the compaction record.
    assert!(raw.contains("chunk 0"));
}

/// Provider-specific reasoning state never crosses a provider or a model boundary.
#[tokio::test]
async fn provider_reasoning_state_is_isolated_across_models_and_providers() {
    // OpenAI -> DeepSeek: Codex reasoning items and tool calls are not replayed.
    let (_fixture, settings, _mock, seen) = deepseek_fixture(vec![deepseek_entry(
        "deepseek-flash",
        Some(&["low", "high"]),
        Some("high"),
    )])
    .await;
    let store = nico_agents::session::Session::open(&settings.sessions, "cross").unwrap();
    store
        .append(&[
            json!({"role": "user", "content": "earlier openai question"}),
            json!({
                "role": "assistant",
                "content": "openai answer",
                "tool_calls": [{"id": "call_oa", "type": "function", "function": {"name": "read", "arguments": "{}"}}],
                "_provider": "openai",
                "_model": "gpt-6.2-sol",
                "_openai_items": [{"type": "reasoning", "encrypted_content": "encrypted-opaque"}],
            }),
            json!({"role": "tool", "tool_call_id": "call_oa", "content": "openai tool output", "_provider": "openai", "_model": "gpt-6.2-sol"}),
        ])
        .unwrap();
    drop(store);
    run_turn(&settings, "cross", "continue here", false)
        .await
        .unwrap();
    let request = chat_requests(&seen)[0].clone();
    let text = request.to_string();
    assert!(!text.contains("encrypted-opaque"), "{text}");
    assert!(!text.contains("_openai_items"), "{text}");
    assert!(!text.contains("call_oa"), "{text}");
    assert!(text.contains("openai answer"), "{text}");
    assert!(
        !request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "tool")
    );

    // OpenAI -> a different OpenAI model: old model reasoning items are not replayed.
    let fixture = Fixture::new();
    openai_credentials(&fixture.path("creds"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mock = {
        let seen = seen.clone();
        MockServer::start(move |request| {
            if request.path.starts_with("/codex/responses") {
                seen.lock().unwrap().push(body(request));
                codex_stream("ok")
            } else {
                Response::json(404, &json!({"error": {"message": "no catalog"}}))
            }
        })
        .await
    };
    let settings = fixture.settings(&mock.url, "openai", "gpt-6.2-sol");
    write_catalog(
        &settings,
        "openai",
        catalog(
            "openai",
            vec![openai_entry("gpt-6.2-sol", &["low", "high"], "low")],
        ),
    );
    agent::prepare(&settings).unwrap();
    let store = nico_agents::session::Session::open(&settings.sessions, "cross-oa").unwrap();
    store
        .append(&[
            json!({"role": "user", "content": "earlier question"}),
            json!({
                "role": "assistant",
                "content": "old model answer",
                "_provider": "openai",
                "_model": "gpt-6.2-old",
                "_openai_items": [{"type": "reasoning", "encrypted_content": "old-model-reasoning"}],
            }),
        ])
        .unwrap();
    drop(store);
    run_turn(&settings, "cross-oa", "next", false)
        .await
        .unwrap();
    let request = chat_requests(&seen)[0].clone();
    let text = request.to_string();
    assert!(!text.contains("old-model-reasoning"), "{text}");
    assert!(text.contains("old model answer"), "{text}");
}

/// Setup and doctor share one verification path: the probe carries the configured
/// effort and no tools, exactly like a real turn would for that model.
#[tokio::test]
async fn setup_verification_sends_the_configured_effort_without_tools() {
    let fixture = Fixture::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mock = {
        let seen = seen.clone();
        MockServer::start(move |request| {
            if request.path.starts_with("/chat/completions") {
                seen.lock().unwrap().push(body(request));
                support::sse_text("OK")
            } else {
                Response::json(404, &json!({"error": {"message": "no catalog"}}))
            }
        })
        .await
    };
    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-flash");
    settings.effort = "high".to_owned();
    write_catalog(
        &settings,
        "deepseek",
        catalog(
            "deepseek",
            vec![deepseek_entry(
                "deepseek-flash",
                Some(&["low", "high", "max"]),
                Some("high"),
            )],
        ),
    );
    let elapsed = nico_agents::setup::verify_model(&settings).await.unwrap();
    assert!(elapsed.as_millis() < 5_000);
    let request = chat_requests(&seen)[0].clone();
    assert_eq!(request["thinking"], json!({"type": "enabled"}));
    assert_eq!(request["reasoning_effort"], "high");
    assert!(request.get("tools").is_none(), "{request}");
}
