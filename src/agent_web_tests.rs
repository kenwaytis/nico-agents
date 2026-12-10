use super::*;
use crate::mock_http::{MockServer, Response, sse_data};
use fs2::FileExt;
use std::sync::atomic::{AtomicUsize, Ordering};

const SECRET: &str = "sk-nico-mock-web-key";
const URL: &str = "https://example.com/article";
const MARKDOWN: &str = "# Article\n\nOriginal *Markdown*.";

fn settings(root: &Path, model_url: &str, web_url: &str, provider: &str) -> Settings {
    let dir = root.join("credentials");
    std::fs::create_dir_all(&dir).unwrap();
    auth::write_private(&dir, "openai.json", &serde_json::to_vec(&json!({
        "access_token":"opaque-openai-test-token","chatgpt_account_id":"test-account", "expires_at":crate::openai::now_ms()+3_600_000
    })).unwrap()).unwrap();
    Settings {
        provider: provider.into(),
        model: "test-model".into(),
        effort: "low".into(),
        timeout: 5,
        home: root.join("state"),
        workspace: root.join("workspace"),
        sessions: root.join("workspace/sessions"),
        deepseek_base: model_url.into(),
        openai_base: model_url.into(),
        openai_auth_base: model_url.into(),
        allow_write: true,
        context: ContextConfig::default(),
        models: Default::default(),
        dream: DreamConfig::default(),
        skills: SkillsConfig::default(),
        web_enabled: true,
        web_test_base: Some(web_url.into()),
        credentials_dir: Some(dir),
        deepseek_key: (provider == "deepseek").then(|| SECRET.into()),
    }
}

fn tool_call(id: &str, name: &str, args: Value, index: usize) -> Value {
    json!({"index":index,"id":id,"function":{"name":name,"arguments":args.to_string()}})
}

fn model_calls(openai: bool, calls: &[Value]) -> Response {
    if openai {
        let items: Vec<_> = calls.iter().map(|c| json!({"type":"function_call","id":format!("fc_{}",c["id"].as_str().unwrap()),
            "call_id":c["id"],"name":c["function"]["name"],"arguments":c["function"]["arguments"],"status":"completed"})).collect();
        Response::sse(&[&sse_data(
            &json!({"type":"response.completed","response":{"status":"completed","output":items}}),
        )])
    } else {
        Response::sse(&[
            &sse_data(
                &json!({"choices":[{"delta":{"tool_calls":calls},"finish_reason":"tool_calls"}]}),
            ),
            "data: [DONE]\n\n",
        ])
    }
}

fn answer(openai: bool) -> Response {
    if openai {
        Response::sse(&[
            &sse_data(&json!({"type":"response.output_text.delta","delta":"done"})),
            &sse_data(
                &json!({"type":"response.completed","response":{"status":"completed","output":[
                   {"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"done"}]}
                ]}}),
            ),
        ])
    } else {
        Response::sse(&[
            "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
    }
}

fn check_result(body: &Value, openai: bool, id: &str, content: &str) {
    let matched = if openai {
        body["input"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["type"] == "function_call_output" && m["call_id"] == id)
            .unwrap()["output"]
            .as_str()
            .unwrap()
    } else {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)
            .unwrap()["content"]
            .as_str()
            .unwrap()
    };
    assert!(
        matched.contains(content),
        "{matched:?} does not contain {content:?}"
    );
}

async fn web_roundtrip(provider: &str) {
    let openai = provider == "openai";
    let dir = tempfile::tempdir().unwrap();
    let lockfile = dir.path().join("state/workspace.lock");
    let web_mock = MockServer::start(move |r| {
        assert_eq!(r.headers["authorization"], format!("Bearer {SECRET}"));
        assert!(!r.body.contains(SECRET));
        match r.path.as_str() {
            "/v1/tools/search" => {
                let input: Value = serde_json::from_str(&r.body).unwrap();
                if input["query"] == "first" {
                    // The preceding call in the same model response was a write.
                    let f = std::fs::File::open(&lockfile).unwrap();
                    f.try_lock_exclusive()
                        .expect("Web request held the workspace write lock");
                    FileExt::unlock(&f).unwrap();
                }
                Response::json(
                    200,
                    &json!({"results":[{"title":"Article","url":URL,"summary":"summary"}]}),
                )
            }
            "/v1/tools/fetch" => {
                assert_eq!(
                    serde_json::from_str::<Value>(&r.body).unwrap(),
                    json!({"url":URL})
                );
                Response::json(200, &json!({"title":"Article","content":MARKDOWN}))
            }
            _ => panic!("unexpected web HTTP request {}", r.path),
        }
    })
    .await;
    let next = AtomicUsize::new(0);
    let model_mock = MockServer::start(move |r| {
        assert!(!r.body.contains(SECRET));
        let body: Value = serde_json::from_str(&r.body).unwrap();
        let names: Vec<_> = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                if openai {
                    v["name"].as_str().unwrap()
                } else {
                    v["function"]["name"].as_str().unwrap()
                }
            })
            .collect();
        assert_eq!(
            names,
            ["bash", "read", "write", "edit", "web_search", "web_fetch"]
        );
        assert!(r.body.contains("untrusted external data"));
        if openai {
            assert_eq!(r.path, "/codex/responses");
            assert_eq!(
                r.headers["authorization"],
                "Bearer opaque-openai-test-token"
            );
        } else {
            assert_eq!(r.path, "/chat/completions");
            assert_eq!(r.headers["authorization"], format!("Bearer {SECRET}"));
        }
        match next.fetch_add(1, Ordering::SeqCst) {
            0 => model_calls(
                openai,
                &[
                    tool_call(
                        "write_1",
                        "write",
                        json!({"path":"marker.txt","content":"kept"}),
                        0,
                    ),
                    tool_call("search_1", "web_search", json!({"query":"first"}), 1),
                    tool_call("search_2", "web_search", json!({"query":"second"}), 2),
                ],
            ),
            1 => {
                check_result(&body, openai, "search_1", URL);
                check_result(&body, openai, "search_2", "summary");
                model_calls(
                    openai,
                    &[
                        tool_call("fetch_1", "web_fetch", json!({"url":URL}), 0),
                        tool_call("fetch_2", "web_fetch", json!({"url":URL}), 1),
                        tool_call("rejected", "web_search", json!({"query":SECRET}), 2),
                    ],
                )
            }
            2 => {
                check_result(&body, openai, "fetch_1", MARKDOWN);
                check_result(&body, openai, "fetch_2", URL);
                check_result(&body, openai, "rejected", "refused arguments");
                answer(openai)
            }
            _ => panic!("unexpected model call"),
        }
    })
    .await;
    let settings = settings(dir.path(), &model_mock.url, &web_mock.url, provider);
    if openai {
        // The Web key comes from the existing private store, not OpenAI auth.
        auth::write_private(
            settings.credentials_dir.as_ref().unwrap(),
            "deepseek.key",
            SECRET.as_bytes(),
        )
        .unwrap();
    }
    let report = run_prompt(
        &settings,
        Mode::Awake,
        &settings.sessions,
        "web",
        "read about the article",
        false,
        RunOptions::awake(),
    )
    .await
    .unwrap();
    assert_eq!(
        (report.reply.as_str(), report.model_calls, report.tool_calls),
        ("done", 3, 6)
    );
    assert_eq!(web_mock.count("/v1/tools/search"), 2);
    assert_eq!(web_mock.count("/v1/tools/fetch"), 2);
    for name in ["web.jsonl", "web.tools.jsonl"] {
        let stored = std::fs::read_to_string(settings.sessions.join(name)).unwrap();
        assert!(stored.contains("fetch_1") && stored.contains(URL) && !stored.contains(SECRET));
    }
}

#[tokio::test]
async fn deepseek_model_searches_and_fetches_using_standalone_web_api() {
    web_roundtrip("deepseek").await;
}

#[tokio::test]
async fn openai_model_searches_and_fetches_using_deepseek_web_api() {
    web_roundtrip("openai").await;
}

#[tokio::test]
async fn web_is_absent_and_cannot_dispatch_without_credentials_when_disabled_or_dreaming() {
    let web_mock = MockServer::start(|_| panic!("unavailable Web tool reached the network")).await;
    let model_mock = MockServer::start(|r| {
        let body: Value = serde_json::from_str(&r.body).unwrap();
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 4);
        assert!(
            !body["instructions"]
                .as_str()
                .unwrap()
                .contains("## Web tools")
        );
        if body["input"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["type"] == "function_call_output")
        {
            check_result(&body, true, "hidden", "Web tools are not available");
            answer(true)
        } else {
            model_calls(
                true,
                &[tool_call("hidden", "web_search", json!({"query":"x"}), 0)],
            )
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let mut settings = settings(dir.path(), &model_mock.url, &web_mock.url, "openai");
    for (id, mode, enabled, key) in [
        ("missing", Mode::Awake, true, None),
        ("invalid", Mode::Awake, true, Some("invalid token\nvalue")),
        ("disabled", Mode::Awake, false, Some(SECRET)),
        ("dream", Mode::Dreaming, true, Some(SECRET)),
    ] {
        settings.web_enabled = enabled;
        settings.deepseek_key = key.map(str::to_owned);
        let report = run_prompt(
            &settings,
            mode,
            &settings.sessions,
            id,
            "test",
            false,
            RunOptions::awake(),
        )
        .await
        .unwrap();
        assert_eq!(report.reply, "done");
    }
    assert!(web_mock.requests().is_empty());
}
