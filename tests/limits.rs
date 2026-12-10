//! Context and request budgets: a long session or a huge tool result must never
//! push one model request past the point where the conversation stops working.

mod support;

use nico_agents::{
    agent::{self, run_turn},
    session,
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use support::{Fixture, MockServer, body, last_tool_result, sse_text, sse_tool};

fn add_turn(settings: &agent::Settings, index: usize, tool_result: &str) {
    let record = session::Session::open(&settings.sessions, "long").unwrap();
    record
        .append(&[
            json!({"role":"user","content":format!("第 {index} 轮问题"),"_at":1_767_225_600_000u64}),
            json!({"role":"tool","tool_call_id":"call","content":tool_result}),
            json!({"role":"assistant","content":"收到"}),
        ])
        .unwrap();
}

#[tokio::test]
async fn a_long_session_compacts_automatically_and_keeps_working() {
    let fixture = Fixture::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let largest = Arc::new(AtomicUsize::new(0));
    let mock = {
        let calls = calls.clone();
        let largest = largest.clone();
        MockServer::start(move |request| {
            calls.fetch_add(1, Ordering::SeqCst);
            let parsed = body(request);
            // Compaction calls have no tools; return a concise handoff summary.
            if parsed.get("tools").is_none() {
                return sse_text("## Summary\nEarlier turns summarized.");
            }
            largest.fetch_max(request.body.len(), Ordering::SeqCst);
            sse_text("还在")
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    // A session that grew to include several large tool results.
    let big = "工".repeat(25_000); // ~75 KiB per turn
    for index in 0..20 {
        add_turn(&settings, index, &big);
    }
    let reply = run_turn(&settings, "long", "继续", false).await.unwrap();
    assert_eq!(reply, "还在");
    // Compaction ran automatically before the main model call!
    assert!(calls.load(Ordering::SeqCst) >= 2);
    let main_requests: Vec<_> = mock
        .requests()
        .into_iter()
        .filter(|r| body(r).get("tools").is_some())
        .collect();
    assert_eq!(main_requests.len(), 1);
    let sent = body(&main_requests[0]);
    let messages = sent["messages"].as_array().unwrap();
    assert!(
        main_requests[0].body.len() < 300 * 1024,
        "request grew to {} bytes",
        main_requests[0].body.len()
    );
    let contents: Vec<String> = messages
        .iter()
        .filter_map(|message| message["content"].as_str().map(str::to_owned))
        .collect();
    assert!(contents.iter().any(|content| content.contains("继续")));
    assert!(
        contents
            .iter()
            .any(|content| content.contains("Context Compaction Summary")),
        "expected compaction summary in active request"
    );
    // Raw history and the new turn are preserved completely in append-only JSONL.
    let stored = std::fs::read_to_string(fixture.path("state/sessions/long.jsonl")).unwrap();
    assert!(stored.contains("第 0 轮问题"));
    assert!(stored.contains("继续"));
    assert!(stored.contains("\"type\":\"compaction\""));
}

#[tokio::test]
async fn a_huge_tool_result_is_capped_before_it_reaches_the_model() {
    let fixture = Fixture::new();
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        MockServer::start(move |request| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                sse_tool("c1", "read", r#"{"path":"large.md","limit":5000}"#)
            } else {
                let result = last_tool_result(request);
                assert!(
                    result.len() < 40 * 1024,
                    "tool result was {} bytes",
                    result.len()
                );
                assert!(
                    result.contains("32.0KB limit") || result.contains("Use offset="),
                    "{result}"
                );
                sse_text("先看一部分")
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    std::fs::write(
        fixture.workspace_file("large.md"),
        "很长的文档内容。".repeat(20_000),
    )
    .unwrap();
    let mut settings = settings;
    settings.context.document_bytes = 262_144;
    let reply = run_turn(&settings, "big-read", "读一下大文档", false)
        .await
        .unwrap();
    assert_eq!(reply, "先看一部分");
    assert_eq!(requests.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn tool_output_is_capped_within_one_turn() {
    let fixture = Fixture::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let last: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
    let mock = {
        let calls = calls.clone();
        let last = last.clone();
        MockServer::start(move |request| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let result = last_tool_result(request);
            if !result.is_empty() {
                *last.lock().unwrap() = Some(result);
            }
            // Four large reads in a row: the fourth must be bounded.
            if n == 0 {
                sse_tool("c1", "read", r#"{"path":"a.md"}"#)
            } else if n == 1 {
                sse_tool("c2", "read", r#"{"path":"b.md"}"#)
            } else if n == 2 {
                sse_tool("c3", "read", r#"{"path":"a.md"}"#)
            } else if n == 3 {
                sse_tool("c4", "read", r#"{"path":"b.md"}"#)
            } else {
                sse_text("够了")
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    for name in ["a.md", "b.md"] {
        std::fs::write(fixture.workspace_file(name), "内容行。".repeat(8_000)).unwrap();
    }
    let reply: String = {
        let mut settings = settings;
        settings.context.document_bytes = 262_144;
        run_turn(&settings, "budget", "读两个文档", false)
            .await
            .unwrap()
    };
    assert_eq!(reply, "够了");
    let last = last.lock().unwrap().clone().unwrap_or_default();
    assert!(
        last.len() <= 48 * 1024 + 400,
        "last tool result was {} bytes",
        last.len()
    );
}

#[test]
fn the_system_prompt_stays_within_its_budget() {
    let fixture = Fixture::new();
    let settings = fixture.settings("http://127.0.0.1:1", "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    let context = nico_agents::workspace::build_system_prompt(
        &settings.workspace,
        agent::Mode::Awake,
        &settings.context,
    )
    .unwrap();
    assert!(
        context.estimated_tokens < settings.context.core_token_budget + 2_000,
        "system prompt is {} tokens",
        context.estimated_tokens
    );
    let dreaming = nico_agents::workspace::build_system_prompt(
        &settings.workspace,
        agent::Mode::Dreaming,
        &settings.context,
    )
    .unwrap();
    assert!(
        dreaming.estimated_tokens < settings.context.core_token_budget + 2_000,
        "dreaming system prompt is {} tokens",
        dreaming.estimated_tokens
    );
    let _: Value = json!({});
}

#[tokio::test]
async fn oversized_tool_arguments_are_refused_before_they_bloat_the_request() {
    let fixture = Fixture::new();
    let largest = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(AtomicUsize::new(0));
    let huge = "文".repeat(60_000); // ~180 KiB of content, far past the per-call cap
    let huge_args = json!({"path": "big-note.md", "content": huge}).to_string();
    let mock = {
        let largest = largest.clone();
        let requests = requests.clone();
        MockServer::start(move |request| {
            largest.fetch_max(request.body.len(), Ordering::SeqCst);
            let n = requests.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                support::sse_tool("c1", "write", &huge_args)
            } else if n == 1 {
                let result = last_tool_result(request);
                assert!(result.contains("bytes of arguments"), "{result}");
                assert!(result.contains("Split large documents"), "{result}");
                // The refused call must not be replayed with its body.
                assert!(
                    !request.body.contains(&"文".repeat(1000)),
                    "the oversized arguments were replayed"
                );
                let small = json!({"path": "small-note.md", "content": "短内容"}).to_string();
                support::sse_tool("c2", "write", &small)
            } else {
                assert!(last_tool_result(request).contains("Created small-note.md"));
                sse_text("分成小份写好了")
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    let reply = run_turn(&settings, "args", "写个大文档", false)
        .await
        .unwrap();
    assert_eq!(reply, "分成小份写好了");
    assert!(
        !fixture.workspace_file("big-note.md").exists(),
        "the refused write ran"
    );
    assert!(fixture.workspace_file("small-note.md").is_file());
    assert!(
        largest.load(Ordering::SeqCst) < 120 * 1024,
        "a request grew to {} bytes",
        largest.load(Ordering::SeqCst)
    );
}

#[tokio::test]
async fn a_turn_that_grows_past_window_compacts_in_loop_and_completes() {
    // v0.6.0: instead of aborting a long turn at a fixed token ceiling,
    // Context Compaction runs inside the active Agent Loop and finishes the task.
    let fixture = Fixture::new();
    let main_calls = Arc::new(AtomicUsize::new(0));
    let compactions = Arc::new(AtomicUsize::new(0));
    let mock = {
        let main_calls = main_calls.clone();
        let compactions = compactions.clone();
        MockServer::start(move |request| {
            let parsed = body(request);
            if parsed.get("tools").is_none() {
                compactions.fetch_add(1, Ordering::SeqCst);
                return sse_text("Summarized prior tool rounds; continue finishing task.");
            }
            let n = main_calls.fetch_add(1, Ordering::SeqCst);
            if n < 6 {
                let text = "说".repeat(6_000);
                let payload = format!(
                    "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                    json!({"choices":[{"delta":{"content":text,"tool_calls":[{"index":0,"id":format!("c{n}"),"function":{"name":"read","arguments":"{\"path\":\"MEMORY.md\"}"}}]}}]}),
                    json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})
                );
                support::Response {
                    status: 200,
                    content_type: "text/event-stream".into(),
                    headers: Vec::new(),
                    chunks: vec![payload.into_bytes()],
                    delay_before: std::time::Duration::ZERO,
                    delay_between: std::time::Duration::ZERO,
                }
            } else {
                sse_text("全部完成")
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    let reply = run_turn(&settings, "runaway", "开始", false).await.unwrap();
    assert_eq!(reply, "全部完成");
    assert!(
        compactions.load(Ordering::SeqCst) >= 1,
        "expected in-loop compaction"
    );
    assert_eq!(main_calls.load(Ordering::SeqCst), 7);
}
