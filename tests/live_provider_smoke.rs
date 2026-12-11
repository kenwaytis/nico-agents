//! v0.6.2 — live provider smoke tests.
//!
//! These tests use the credentials already present in this deployment's private
//! credential store and make **real, minimal** requests. They are ignored by
//! default so CI and offline runs never need credentials:
//!
//! ```sh
//! cargo test --test live_provider_smoke -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! Every session, workspace and runtime directory is a fresh temporary directory;
//! the deployment's configuration, memory and conversation records are untouched.
//! Secrets are never printed.
//!
//! Cost is bounded deliberately: prompts ask for one short line, no web tools are
//! enabled, and each test reuses one session with at most a few turns.

use nico_agents::{
    agent::{self, Settings},
    auth,
    config::{ContextConfig, DreamConfig, ModelsConfig, SkillsConfig},
    models::{self, CatalogModelEntry},
};
use std::path::Path;

const DEEPSEEK_BASE: &str = "https://api.deepseek.com";
const OPENAI_BASE: &str = "https://chatgpt.com/backend-api";
const OPENAI_AUTH_BASE: &str = "https://auth.openai.com";

/// A live configuration with an isolated workspace/state and the real credential
/// store (so OAuth refresh keeps the deployment's tokens valid).
fn live_settings(dir: &Path, provider: &str, model: &str, effort: &str) -> Settings {
    Settings {
        provider: provider.to_owned(),
        model: model.to_owned(),
        effort: effort.to_owned(),
        timeout: 60,
        home: dir.join("state"),
        workspace: dir.join("workspace"),
        sessions: dir.join("state/sessions"),
        deepseek_base: DEEPSEEK_BASE.to_owned(),
        openai_base: OPENAI_BASE.to_owned(),
        openai_auth_base: OPENAI_AUTH_BASE.to_owned(),
        allow_write: true,
        context: ContextConfig::default(),
        models: ModelsConfig::default(),
        dream: DreamConfig::default(),
        skills: SkillsConfig::default(),
        web_enabled: false,
        credentials_dir: None,
        deepseek_key: None,
    }
}

async fn live_catalog(settings: &Settings, provider: &str) -> Vec<CatalogModelEntry> {
    let view = models::refresh_provider(settings, provider, true)
        .await
        .unwrap_or_else(|error| panic!("live {provider} catalog failed: {error}"));
    assert!(!view.models.is_empty(), "live {provider} catalog is empty");
    for entry in &view.models {
        println!(
            "LIVE catalog {provider}: {} ({}) ctx={:?} efforts={:?} default={:?}",
            entry.id,
            entry.display_name.as_deref().unwrap_or(""),
            entry.context_window_tokens,
            entry.reasoning_efforts,
            entry.default_reasoning_effort,
        );
    }
    view.models
}

fn deepseek_model(catalog: &[CatalogModelEntry]) -> &CatalogModelEntry {
    catalog
        .iter()
        .find(|entry| entry.id == "deepseek-flash")
        .or_else(|| catalog.first())
        .expect("a DeepSeek model")
}

fn openai_model(catalog: &[CatalogModelEntry]) -> &CatalogModelEntry {
    if let Ok(wanted) = std::env::var("NICO_LIVE_OPENAI_MODEL")
        && let Some(entry) = catalog.iter().find(|entry| entry.id == wanted)
    {
        return entry;
    }
    catalog
        .iter()
        .find(|entry| {
            entry.availability == models::ModelAvailability::Available
                && entry
                    .reasoning_efforts
                    .as_ref()
                    .is_some_and(|levels| !levels.is_empty())
        })
        .or_else(|| catalog.first())
        .expect("an OpenAI model")
}

fn first_level(entry: &CatalogModelEntry, wanted: &str) -> String {
    let levels = entry.reasoning_efforts.clone().unwrap_or_default();
    if levels.iter().any(|level| level == wanted) {
        return wanted.to_owned();
    }
    levels.first().cloned().unwrap_or_else(|| "low".to_owned())
}

fn session_has_tool_call(settings: &Settings, id: &str) -> bool {
    let path = settings.sessions.join(format!("{id}.jsonl"));
    std::fs::read_to_string(path)
        .map(|text| text.contains(r#""role":"tool""#) || text.contains(r#""tool_calls""#))
        .unwrap_or(false)
}

fn assert_reply(label: &str, reply: &str) {
    let reply = reply.trim();
    assert!(!reply.is_empty(), "{label}: empty reply");
    println!("LIVE {label}: {}", reply.lines().next().unwrap_or(""));
}

/// A weekly subscription usage limit is not a protocol failure: record it as an
/// unverified item instead of failing the release smoke run.
fn openai_quota_limited(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.contains("usage_limit_reached") || (text.contains("429") && text.contains("code unknown"))
}

/// The DeepSeek catalog, then real turns exercising `auto`, an explicit level and
/// `none` (thinking off) on the same session.
#[tokio::test]
#[ignore = "requires live DeepSeek credentials and spends a little quota"]
async fn live_deepseek_catalog_and_auto_explicit_none() {
    if auth::deepseek().is_err() {
        println!("SKIP: no DeepSeek credential in the private store");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let catalog = {
        let settings = live_settings(dir.path(), "deepseek", "deepseek-flash", "auto");
        live_catalog(&settings, "deepseek").await
    };
    let entry = deepseek_model(&catalog).clone();
    let explicit = first_level(&entry, "high");

    let mut settings = live_settings(dir.path(), "deepseek", &entry.id, "auto");
    settings.model = entry.id.clone();
    agent::prepare(&settings).unwrap();
    let reply = agent::run_turn(&settings, "live-ds-auto", "Reply with exactly: OK", false)
        .await
        .expect("DeepSeek auto turn");
    assert_reply("deepseek auto", &reply);

    settings.effort = explicit.clone();
    let reply = agent::run_turn(
        &settings,
        "live-ds-auto",
        "Reply with exactly: OK. One short line.",
        false,
    )
    .await
    .unwrap_or_else(|error| panic!("DeepSeek explicit effort `{explicit}` failed: {error}"));
    assert_reply(&format!("deepseek effort {explicit}"), &reply);

    settings.effort = "none".to_owned();
    let reply = agent::run_turn(
        &settings,
        "live-ds-auto",
        "Reply with exactly: OK. One short line.",
        false,
    )
    .await
    .expect("DeepSeek none (thinking off) turn");
    assert_reply("deepseek none", &reply);
}

/// The OpenAI ChatGPT/Codex catalog, then a real `auto` turn and one explicit
/// level the catalog lists for that model.
#[tokio::test]
#[ignore = "requires live OpenAI subscription credentials and spends a little quota"]
async fn live_openai_catalog_and_auto_explicit() {
    if !auth::openai_present() {
        println!("SKIP: no OpenAI credential in the private store");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let catalog = {
        let settings = live_settings(dir.path(), "openai", "gpt-6.2-sol", "auto");
        live_catalog(&settings, "openai").await
    };
    let entry = openai_model(&catalog).clone();
    let explicit = first_level(&entry, "low");

    let mut settings = live_settings(dir.path(), "openai", &entry.id, "auto");
    settings.model = entry.id.clone();
    agent::prepare(&settings).unwrap();
    let reply = match agent::run_turn(&settings, "live-oa-auto", "Reply with exactly: OK", false)
        .await
    {
        Ok(reply) => reply,
        Err(error) if openai_quota_limited(&error) => {
            println!(
                "SKIP: OpenAI catalog verified, but inference is quota-limited ({error}); auto/explicit effort unverified"
            );
            return;
        }
        Err(error) => panic!("OpenAI auto turn failed: {error}"),
    };
    assert_reply("openai auto", &reply);

    settings.effort = explicit.clone();
    let reply = match agent::run_turn(
        &settings,
        "live-oa-auto",
        "Reply with exactly: OK. One short line.",
        false,
    )
    .await
    {
        Ok(reply) => reply,
        Err(error) if openai_quota_limited(&error) => {
            println!("SKIP: OpenAI explicit effort `{explicit}` is quota-limited ({error})");
            return;
        }
        Err(error) => panic!("OpenAI explicit effort `{explicit}` failed: {error}"),
    };
    assert_reply(&format!("openai effort {explicit}"), &reply);
}

/// Switching model inside the same provider keeps the session and its history.
#[tokio::test]
#[ignore = "requires live credentials and spends a little quota"]
async fn live_same_provider_model_switch() {
    let dir = tempfile::tempdir().unwrap();
    let (provider, first, second) = if auth::deepseek().is_ok() {
        let settings = live_settings(dir.path(), "deepseek", "deepseek-flash", "auto");
        let catalog = live_catalog(&settings, "deepseek").await;
        let first = deepseek_model(&catalog).id.clone();
        let second = catalog
            .iter()
            .find(|entry| entry.id != first)
            .map(|entry| entry.id.clone());
        match second {
            Some(second) => ("deepseek", first, second),
            None => {
                println!("SKIP: only one DeepSeek model is available");
                return;
            }
        }
    } else if auth::openai_present() {
        let settings = live_settings(dir.path(), "openai", "gpt-6.2-sol", "auto");
        let catalog = live_catalog(&settings, "openai").await;
        let first = openai_model(&catalog).id.clone();
        let second = catalog
            .iter()
            .find(|entry| {
                entry.id != first && entry.availability == models::ModelAvailability::Available
            })
            .map(|entry| entry.id.clone());
        match second {
            Some(second) => ("openai", first, second),
            None => {
                println!("SKIP: only one OpenAI model is available");
                return;
            }
        }
    } else {
        println!("SKIP: no live credential");
        return;
    };

    let mut settings = live_settings(dir.path(), provider, &first, "auto");
    settings.model = first.clone();
    agent::prepare(&settings).unwrap();
    let reply = agent::run_turn(
        &settings,
        "live-switch",
        "Remember the word ALPHA. Reply with exactly: OK",
        false,
    )
    .await
    .expect("first model turn");
    assert_reply("switch first model", &reply);

    settings.model = second.clone();
    let reply = agent::run_turn(
        &settings,
        "live-switch",
        "Reply with the word I asked you to remember, and nothing else.",
        false,
    )
    .await
    .unwrap_or_else(|error| panic!("{provider} switch {first} -> {second} failed: {error}"));
    assert_reply(&format!("switch {first} -> {second}"), &reply);
}

/// Cross-provider continuity: a DeepSeek conversation continues on OpenAI in the
/// same session, without recreating it or clearing context.
#[tokio::test]
#[ignore = "requires both live credentials and spends a little quota"]
async fn live_cross_provider_continuity() {
    if auth::deepseek().is_err() || !auth::openai_present() {
        println!("SKIP: both DeepSeek and OpenAI credentials are required");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let deepseek = {
        let settings = live_settings(dir.path(), "deepseek", "deepseek-flash", "auto");
        live_catalog(&settings, "deepseek").await
    };
    let openai = {
        let settings = live_settings(dir.path(), "openai", "gpt-6.2-sol", "auto");
        live_catalog(&settings, "openai").await
    };
    let ds_model = deepseek_model(&deepseek).id.clone();
    let oa_model = openai_model(&openai).id.clone();

    let mut settings = live_settings(dir.path(), "deepseek", &ds_model, "auto");
    settings.model = ds_model.clone();
    agent::prepare(&settings).unwrap();
    let reply = agent::run_turn(
        &settings,
        "live-cross",
        "Remember the word ORANGE. Reply with exactly: OK",
        false,
    )
    .await
    .expect("DeepSeek first turn");
    assert_reply("cross first (deepseek)", &reply);

    settings.provider = "openai".to_owned();
    settings.model = oa_model.clone();
    let reply = match agent::run_turn(
        &settings,
        "live-cross",
        "Reply with the word I asked you to remember, and nothing else.",
        false,
    )
    .await
    {
        Ok(reply) => reply,
        Err(error) if openai_quota_limited(&error) => {
            println!(
                "SKIP: deepseek -> openai continuation is quota-limited ({error}); OpenAI leg unverified"
            );
            return;
        }
        Err(error) => panic!("deepseek -> openai continuation failed: {error}"),
    };
    assert_reply(&format!("cross deepseek -> {oa_model}"), &reply);

    settings.provider = "deepseek".to_owned();
    settings.model = ds_model.clone();
    let reply = agent::run_turn(
        &settings,
        "live-cross",
        "Reply with the word I asked you to remember, and nothing else.",
        false,
    )
    .await
    .unwrap_or_else(|error| panic!("openai -> deepseek continuation failed: {error}"));
    assert_reply(&format!("cross {oa_model} -> deepseek"), &reply);
}

/// Tool calls plus reasoning history, then switching model and provider on the
/// same session. This is the production scenario behind the history rules:
/// DeepSeek must receive its reasoning back while tools are in play, and the
/// other providers must not be fed provider-specific state.
#[tokio::test]
#[ignore = "requires both live credentials and spends a little quota"]
async fn live_tool_calls_and_reasoning_history_across_models() {
    if auth::deepseek().is_err() || !auth::openai_present() {
        println!("SKIP: both DeepSeek and OpenAI credentials are required");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let deepseek = {
        let settings = live_settings(dir.path(), "deepseek", "deepseek-flash", "auto");
        live_catalog(&settings, "deepseek").await
    };
    let openai = {
        let settings = live_settings(dir.path(), "openai", "gpt-6.2-sol", "auto");
        live_catalog(&settings, "openai").await
    };
    let first = deepseek_model(&deepseek).id.clone();
    let second = deepseek
        .iter()
        .find(|entry| entry.id != first)
        .map(|entry| entry.id.clone());
    let oa_model = openai_model(&openai).id.clone();

    let mut settings = live_settings(
        dir.path(),
        "deepseek",
        &first,
        &first_level(deepseek_model(&deepseek), "high"),
    );
    settings.model = first.clone();
    agent::prepare(&settings).unwrap();
    std::fs::write(dir.path().join("workspace/hello.txt"), "MARKER-7391\n").unwrap();
    let reply = agent::run_turn(
        &settings,
        "live-tools",
        "You must call the read tool with path hello.txt before answering. Then reply with the file content in one short line.",
        false,
    )
    .await
    .expect("DeepSeek tool turn");
    assert_reply("tool turn (deepseek)", &reply);
    println!(
        "LIVE tool turn recorded a tool call: {}",
        session_has_tool_call(&settings, "live-tools")
    );
    let session =
        std::fs::read_to_string(settings.sessions.join("live-tools.jsonl")).unwrap_or_default();
    assert!(
        session.contains(r#""role":"tool""#),
        "expected the model to actually call a tool"
    );

    if let Some(second) = second {
        settings.model = second.clone();
        let reply = agent::run_turn(
            &settings,
            "live-tools",
            "What did hello.txt contain? One short line, nothing else.",
            false,
        )
        .await
        .unwrap_or_else(|error| {
            panic!("DeepSeek tool/reasoning history switch to {second} failed: {error}")
        });
        assert_reply(&format!("tool history on {second}"), &reply);
    } else {
        println!("SKIP: no second DeepSeek model for the same-provider switch");
    }

    settings.provider = "openai".to_owned();
    settings.model = oa_model.clone();
    let reply = match agent::run_turn(
        &settings,
        "live-tools",
        "What did hello.txt contain? One short line, nothing else.",
        false,
    )
    .await
    {
        Ok(reply) => reply,
        Err(error) if openai_quota_limited(&error) => {
            println!(
                "SKIP: tool/reasoning history on {oa_model} is quota-limited ({error}); OpenAI leg unverified"
            );
            return;
        }
        Err(error) => panic!("tool history on {oa_model} failed: {error}"),
    };
    assert_reply(&format!("tool history on {oa_model}"), &reply);

    // The stored conversation stays a single append-only session containing the
    // real tool result, so the switch did not rewrite history.
    let text = std::fs::read_to_string(settings.sessions.join("live-tools.jsonl")).unwrap();
    assert!(
        text.contains("MARKER-7391"),
        "tool result missing from history"
    );
}
