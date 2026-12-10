mod support;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use nico_agents::{
    agent::{Settings, run_turn},
    model,
    openai::Client,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use support::{MockServer, Response, sse_data};

fn deepseek_sse(content: &str) -> Vec<String> {
    vec![
        sse_data(&json!({"choices":[{"delta":{"content":content}}]})),
        sse_data(&json!({"choices":[{"delta":{},"finish_reason":"stop"}]})),
        "data: [DONE]\n\n".to_owned(),
    ]
}

fn deepseek_tool_sse(id: &str, name: &str, arguments: &str) -> Vec<String> {
    vec![
        sse_data(
            &json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":id,"function":{"name":name,"arguments":arguments}}]}}]}),
        ),
        sse_data(&json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})),
        "data: [DONE]\n\n".to_owned(),
    ]
}

fn settings(
    dir: &tempfile::TempDir,
    deepseek_base: &str,
    model: &str,
    provider: &str,
    provider_dir: Option<PathBuf>,
) -> Settings {
    Settings {
        provider: provider.to_owned(),
        model: model.to_owned(),
        effort: "low".into(),
        timeout: 5,
        home: dir.path().join("state"),
        workspace: dir.path().join("workspace"),
        sessions: dir.path().join("state/sessions"),
        deepseek_base: deepseek_base.to_owned(),
        openai_base: deepseek_base.to_owned(),
        openai_auth_base: deepseek_base.to_owned(),
        allow_write: true,
        context: nico_agents::config::ContextConfig::default(),
        models: nico_agents::config::ModelsConfig::default(),
        dream: nico_agents::config::DreamConfig::default(),
        skills: nico_agents::config::SkillsConfig::default(),
        web_enabled: false,
        credentials_dir: provider_dir,
        deepseek_key: Some("test-key".into()),
    }
}

fn deepseek_body(content: &str) -> Vec<String> {
    deepseek_sse(content)
}

fn refs(chunks: &[String]) -> Vec<&str> {
    chunks.iter().map(String::as_str).collect()
}

#[tokio::test]
async fn deepseek_fragmented_stream_parses() {
    let mock = MockServer::start(|request| {
        assert!(request.headers["authorization"] == "Bearer test-key");
        assert!(request.body.contains("\"stream\":true"));
        Response::sse(&[
            "data: {\"choices\":[{\"delta\":{\"cont",
            "ent\":\"hello \"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"fi",
            "nish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        ])
    })
    .await;
    let reply = model::complete(&mock.url, "test-key", "system", &[], false, "m", 5)
        .await
        .unwrap();
    assert_eq!(reply["content"], "hello world");
    assert_eq!(mock.count("/chat/completions"), 1);
}

#[tokio::test]
async fn deepseek_truncated_stream_is_not_retried() {
    let mock = MockServer::start(|_| {
        Response::sse(&["data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n"])
    })
    .await;
    let error = model::complete(&mock.url, "test-key", "system", &[], false, "m", 5)
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("stream interrupted"), "{error}");
    assert_eq!(mock.count("/chat/completions"), 1);
}

#[tokio::test]
async fn deepseek_tool_call_and_result_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("workspace")).unwrap();
    std::fs::write(dir.path().join("workspace/hello.txt"), "secret marker").unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        MockServer::start(move |request| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                Response::sse(&refs(&deepseek_tool_sse(
                    "call_1",
                    "read",
                    "{\"path\":\"hello.txt\"}",
                )))
            } else {
                assert!(request.body.contains("secret marker"));
                assert!(request.body.contains("tool_call_id"));
                Response::sse(&refs(&deepseek_sse("marker is secret marker")))
            }
        })
    }
    .await;
    let settings = settings(&dir, &mock.url, "deepseek-chat", "deepseek", None);
    let reply = run_turn(&settings, "proto", "read the marker", false)
        .await
        .unwrap();
    assert_eq!(reply, "marker is secret marker");
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    let tool_log =
        std::fs::read_to_string(dir.path().join("state/sessions/proto.tools.jsonl")).unwrap();
    assert!(tool_log.contains("\"started\""));
    assert!(tool_log.contains("\"finished\""));
}

#[tokio::test]
async fn deepseek_transient_status_is_retried_once() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let calls = calls.clone();
        MockServer::start(move |_| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                Response::json(503, &json!({"error":"unavailable"}))
            } else {
                Response::sse(&refs(&deepseek_sse("recovered")))
            }
        })
    }
    .await;
    let reply = model::complete(&mock.url, "test-key", "system", &[], false, "m", 5)
        .await
        .unwrap();
    assert_eq!(reply["content"], "recovered");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn deepseek_client_error_is_not_retried() {
    let mock = MockServer::start(|_| Response::json(400, &json!({"error":"bad"}))).await;
    let error = model::complete(&mock.url, "test-key", "system", &[], false, "m", 5)
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("400"));
    assert_eq!(mock.count("/chat/completions"), 1);
}

#[tokio::test]
async fn deepseek_timeout_is_bounded() {
    let mock = MockServer::start(|_| {
        Response::sse(&refs(&deepseek_sse("late"))).delayed(Duration::from_secs(5))
    })
    .await;
    let started = std::time::Instant::now();
    let error = model::complete(&mock.url, "test-key", "system", &[], false, "m", 1)
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("model request failed") || error.contains("timed out"),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(4));
}

fn jwt(label: &str, exp_seconds: u64) -> String {
    let payload = json!({
        "https://api.openai.com/auth": {"chatgpt_account_id": "acct"},
        "exp": exp_seconds,
        "label": label
    });
    format!(
        "header.{}.signature",
        URL_SAFE_NO_PAD.encode(payload.to_string())
    )
}

fn write_openai_credentials(dir: &std::path::Path) -> String {
    std::fs::create_dir_all(dir).unwrap();
    let token = jwt("test", (nico_agents::openai::now_ms() / 1000) + 3600);
    let value = json!({"access_token":token, "refresh_token":"refresh", "expires_at": nico_agents::openai::now_ms()+3_600_000});
    nico_agents::auth::write_private(dir, "openai.json", &serde_json::to_vec(&value).unwrap())
        .unwrap();
    token
}

#[tokio::test]
async fn openai_tool_call_round_trip_through_production_path() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("workspace")).unwrap();
    std::fs::write(dir.path().join("workspace/hello.txt"), "openai marker").unwrap();
    let creds = dir.path().join("creds");
    let token = write_openai_credentials(&creds);
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        let token = token.clone();
        MockServer::start(move |request| {
            assert_eq!(request.headers["authorization"], format!("Bearer {token}"));
            assert_eq!(request.headers["chatgpt-account-id"], "acct");
            let n = requests.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                let item = json!({"type":"function_call","id":"fc_1","call_id":"call_1","name":"read","arguments":"{\"path\":\"hello.txt\"}","status":"completed"});
                Response::sse(&[
                    &sse_data(&json!({"type":"response.output_item.done","output_index":0,"item":item})),
                    &sse_data(&json!({"type":"response.completed","response":{"status":"completed","output":[item]}})),
                ])
            } else {
                assert!(request.body.contains("openai marker"));
                assert!(request.body.contains("function_call_output"));
                assert!(request.body.contains("call_1"));
                Response::sse(&[
                    &sse_data(&json!({"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"thinking"})),
                    &sse_data(&json!({"type":"response.output_text.delta","output_index":1,"delta":"openai marker is "})),
                    &sse_data(&json!({"type":"response.output_text.delta","output_index":1,"delta":"present"})),
                    &sse_data(&json!({"type":"response.completed","response":{"status":"completed","output":[
                        {"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"thinking"}],"encrypted_content":"opaque"},
                        {"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"openai marker is present"}]}
                    ]}})),
                ])
            }
        })
    }
    .await;
    let settings = settings(&dir, &mock.url, "gpt-test", "openai", Some(creds));
    let reply = run_turn(&settings, "openai-proto", "read it", false)
        .await
        .unwrap();
    assert_eq!(reply, "openai marker is present");
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    let session =
        std::fs::read_to_string(dir.path().join("state/sessions/openai-proto.jsonl")).unwrap();
    assert!(session.contains("\"_openai_items\""));
    assert!(session.contains("opaque"));
}

#[tokio::test]
async fn openai_fragmented_stream_and_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let creds = dir.path().join("creds");
    write_openai_credentials(&creds);
    let mock = MockServer::start(|_| {
        Response::sse(&[
            "data: {\"type\":\"response.output_text.del",
            "ta\",\"output_index\":0,\"delta\":\"hel",
            "lo\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[]}}\n\n",
        ])
    })
    .await;
    let client = Client::new(&mock.url, "http://unused", creds.clone(), 5).unwrap();
    let reply = client
        .complete("m", "low", "system", &[], false)
        .await
        .unwrap();
    assert_eq!(reply["content"], "hello");

    let truncated = MockServer::start(|_| {
        Response::sse(&["data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"x\"}\n\n"])
    })
    .await;
    let client = Client::new(&truncated.url, "http://unused", creds, 5).unwrap();
    let error = client
        .complete("m", "low", "system", &[], false)
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("response.completed"), "{error}");
}

#[tokio::test]
async fn ilink_requests_use_production_headers_and_body() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|request| {
        if request.path.starts_with("/ilink/bot/getupdates") {
            assert_eq!(request.headers["authorization"], "Bearer token");
            assert_eq!(request.headers["authorizationtype"], "ilink_bot_token");
            assert_eq!(request.headers["ilink-app-id"], "bot");
            let body: Value = serde_json::from_str(&request.body).unwrap();
            assert_eq!(body["get_updates_buf"], "");
            Response::json(200, &json!({"ret":0,"msgs":[],"get_updates_buf":"next"}))
        } else {
            Response::json(200, &json!({"ret":0}))
        }
    })
    .await;
    let ep =
        nico_agents::ilink::Endpoint::new(&mock.url, "token", "owner", dir.path().to_path_buf())
            .unwrap();
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    nico_agents::ilink::poll_once(&ep, &mut state, &|_: String, _: String| async {
        Ok::<String, anyhow::Error>("x".into())
    })
    .await
    .unwrap();
    assert_eq!(state["cursor"], "next");
}

#[tokio::test]
async fn ilink_poll_errors_are_classified() {
    let dir = tempfile::tempdir().unwrap();
    let unauthorized = MockServer::start(|_| Response::json(401, &json!({}))).await;
    let ep = nico_agents::ilink::Endpoint::new(
        &unauthorized.url,
        "token",
        "owner",
        dir.path().to_path_buf(),
    )
    .unwrap();
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    let error = nico_agents::ilink::poll_once(&ep, &mut state, &|_: String, _: String| async {
        Ok::<String, anyhow::Error>("x".into())
    })
    .await
    .err()
    .unwrap();
    assert!(matches!(error, nico_agents::ilink::PollError::Auth(_)));

    let unavailable = MockServer::start(|_| Response::json(503, &json!({}))).await;
    let ep = nico_agents::ilink::Endpoint::new(
        &unavailable.url,
        "token",
        "owner",
        dir.path().to_path_buf(),
    )
    .unwrap();
    let error = nico_agents::ilink::poll_once(&ep, &mut state, &|_: String, _: String| async {
        Ok::<String, anyhow::Error>("x".into())
    })
    .await
    .err()
    .unwrap();
    assert!(matches!(error, nico_agents::ilink::PollError::Transient(_)));

    let paused = MockServer::start(|_| Response::json(200, &json!({"ret":-14}))).await;
    let ep =
        nico_agents::ilink::Endpoint::new(&paused.url, "token", "owner", dir.path().to_path_buf())
            .unwrap();
    let error = nico_agents::ilink::poll_once(&ep, &mut state, &|_: String, _: String| async {
        Ok::<String, anyhow::Error>("x".into())
    })
    .await
    .err()
    .unwrap();
    assert!(matches!(error, nico_agents::ilink::PollError::Auth(_)));
}

#[test]
fn deepseek_body_builder_keeps_expected_shape() {
    let chunks = deepseek_body("x");
    assert!(chunks.last().unwrap().contains("[DONE]"));
}
