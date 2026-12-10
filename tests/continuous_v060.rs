//! v0.6.0 Continuous Agent Runtime integration & regression tests.
//!
//! Covers:
//! - Continuous Awake & Dreaming execution well past legacy call/experience budgets
//! - Automatic, multi-pass, overflow-triggered, independent-model, and manual Context Compaction
//! - Tool-call protocol validity across compaction boundaries & raw history preservation
//! - Shared Awake + Dreaming compaction without premature Dreaming checkpoint advancement
//! - Calendar-driven Daily Session Rotation, deferred rotation when busy, user-priority yield,
//!   multi-day catch-up, idempotency, DST boundaries, and Dreaming-disabled rotation
//! - Crash recovery (model call, pending tool, finished-in-tools-log replay without re-exec,
//!   compaction crash, rotation crash, and side-effectful in-flight confirmation guard)
//! - Cross-process task cancellation
//! - Legacy v0.5.0 config/session migration and 4-language CLI observability

mod support;

use nico_agents::{
    agent::{self, Mode, RunOptions},
    config, dream, lifecycle,
    runtime::{Activity, RunCancelled},
    session::Session,
    task::{self, RecoveryPlan, TaskPhase, TaskRecord, ToolCallStatus, ToolSideEffect, ToolStep},
    tz::{Clock, DailyTime, TimeZone},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};
use support::{Fixture, MockServer, Response, body, sse_data, sse_text, sse_tool, system_prompt};

struct ManualClock(Arc<AtomicU64>);

impl ManualClock {
    fn new(ms: u64) -> Self {
        Self(Arc::new(AtomicU64::new(ms)))
    }
    fn set(&self, ms: u64) {
        self.0.store(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn is_compaction_request(request: &support::Request) -> bool {
    let parsed = body(request);
    let sys = system_prompt(request);
    sys.contains("runtime Context Compaction")
        || (parsed.get("tools").is_none()
            && parsed
                .get("instructions")
                .and_then(Value::as_str)
                .is_none_or(|s| s.contains("runtime Context Compaction")))
}

/// Verifies that every `tool` message immediately follows an `assistant` message
/// declaring its `tool_call_id`, and no `assistant(tool_calls)` is left dangling
/// without its corresponding `tool` replies.
fn assert_valid_deepseek_protocol(messages: &[Value]) {
    let mut i = 0;
    while i < messages.len() {
        let role = messages[i]["role"].as_str().unwrap_or("");
        assert_ne!(
            role, "tool",
            "orphan `tool` message at index {i} without preceding assistant(tool_calls): {messages:?}"
        );
        if role == "assistant"
            && let Some(calls) = messages[i]["tool_calls"].as_array()
            && !calls.is_empty()
        {
            let expected: Vec<&str> = calls.iter().filter_map(|c| c["id"].as_str()).collect();
            let mut seen = Vec::new();
            let mut j = i + 1;
            while j < messages.len() && messages[j]["role"].as_str() == Some("tool") {
                if let Some(id) = messages[j]["tool_call_id"].as_str() {
                    seen.push(id);
                }
                j += 1;
            }
            assert_eq!(
                seen, expected,
                "assistant tool_calls at {i} did not match following tool replies: expected={expected:?} seen={seen:?}"
            );
            i = j;
            continue;
        }
        i += 1;
    }
}

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_nico-agents")
}

struct CliEnv {
    dir: tempfile::TempDir,
}

impl CliEnv {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn run(&self, args: &[&str], extra_env: &[(&str, &str)]) -> (bool, String, String) {
        let mut cmd = Command::new(bin());
        cmd.args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("NICO_WORKSPACE", self.path("workspace"))
            .env("NICO_NO_COLOR", "1");
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

// =========================================================================
// 1. Continuous Work (no artificial call/experience limits)
// =========================================================================

#[tokio::test]
async fn awake_executes_over_100_tool_and_model_calls_without_budget_abort() {
    let fixture = Fixture::new();
    let total_steps = 105usize;
    let step = Arc::new(AtomicUsize::new(0));
    let mock = {
        let step = step.clone();
        MockServer::start(move |req| {
            if is_compaction_request(req) {
                return sse_text("## Summary\nContinuing long 105-step task.");
            }
            let n = step.fetch_add(1, Ordering::SeqCst);
            if n < total_steps {
                sse_tool(&format!("call_{n}"), "read", r#"{"path":"counter.txt"}"#)
            } else {
                sse_text("Completed all 105 steps continuously.")
            }
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    settings.context.window_tokens = Some(128_000);
    agent::prepare(&settings).unwrap();
    std::fs::write(fixture.workspace_file("counter.txt"), "ok\n").unwrap();

    let reply = agent::run_turn(&settings, "marathon", "Run 105 steps", false)
        .await
        .unwrap();
    assert_eq!(reply, "Completed all 105 steps continuously.");

    let record = task::load(&settings.home, "marathon")
        .unwrap()
        .expect("task record persisted");
    assert_eq!(record.phase, TaskPhase::Completed);
    assert_eq!(record.tool_calls, total_steps as u64);
    assert!(record.model_calls >= (total_steps + 1) as u64);
}

#[tokio::test]
async fn dreaming_drains_large_multi_page_experience_beyond_old_limits() {
    let fixture = Fixture::new();
    let dream_calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let dream_calls = dream_calls.clone();
        MockServer::start(move |req| {
            if is_compaction_request(req) {
                return sse_text("## Dream Summary\nMerged earlier pages cleanly.");
            }
            let n = dream_calls.fetch_add(1, Ordering::SeqCst);
            // Make 2 tool calls per page across ~14 pages => >28 model calls (> old 12 cap).
            if n.is_multiple_of(3) {
                sse_tool(&format!("rd_{n}"), "read", r#"{"path":"MEMORY.md"}"#)
            } else if n % 3 == 1 {
                sse_tool(&format!("rd2_{n}"), "read", r#"{"path":"SOUL.md"}"#)
            } else {
                sse_text("Page consolidated.")
            }
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    // Small page size so >100 KiB splits across many pages and drains completely in ONE run.
    settings.dream.experience_page_bytes = 8 * 1024;
    agent::prepare(&settings).unwrap();

    // Seed ~110 KiB of conversation history across 2 sessions (well past old 48 KiB cap).
    let payload = "Detailed user engineering experience entry. ".repeat(120);
    for sess_name in ["day-a", "day-b"] {
        let s = Session::open(&settings.sessions, sess_name).unwrap();
        for i in 0..12 {
            s.append(&[
                json!({"role":"user","content":format!("{sess_name} #{i}: {payload}"),"_at":1_767_225_600_000u64 + i}),
                json!({"role":"assistant","content":format!("Ack {sess_name} #{i}")}),
            ])
            .unwrap();
        }
    }

    let activity = Activity::new();
    let report = dream::run_once(
        &settings,
        &activity,
        dream::Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, dream::Status::Completed);
    assert!(
        report.sessions >= 2,
        "expected both sessions drained: {report:?}"
    );
    assert!(
        dream_calls.load(Ordering::SeqCst) > 20,
        "expected >20 model calls across multi-page drain, got {}",
        dream_calls.load(Ordering::SeqCst)
    );

    // Immediately running again finds zero unread experience (all drained).
    let second = dream::run_once(
        &settings,
        &activity,
        dream::Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(second.status, dream::Status::Skipped);
}

// =========================================================================
// 2. Context Compaction (multi-pass, protocol, overflow, independent model, Dreaming)
// =========================================================================

#[tokio::test]
async fn awake_triggers_multiple_compactions_in_single_task_preserving_protocol_and_raw_history() {
    let fixture = Fixture::new();
    let main_step = Arc::new(AtomicUsize::new(0));
    let compactions_seen = Arc::new(AtomicUsize::new(0));
    let protocol_checks = Arc::new(AtomicUsize::new(0));

    let mock = {
        let main_step = main_step.clone();
        let compactions_seen = compactions_seen.clone();
        let protocol_checks = protocol_checks.clone();
        MockServer::start(move |req| {
            let parsed = body(req);
            if is_compaction_request(req) {
                let c = compactions_seen.fetch_add(1, Ordering::SeqCst) + 1;
                return sse_text(&format!(
                    "## Compaction #{c}\n- Active multi-step file inspection in progress."
                ));
            }
            let msgs = parsed["messages"].as_array().expect("messages array");
            // Skip index 0 (system prompt) and verify strict assistant(tool_calls)->tool pairing.
            assert_valid_deepseek_protocol(&msgs[1..]);
            protocol_checks.fetch_add(1, Ordering::SeqCst);

            let n = main_step.fetch_add(1, Ordering::SeqCst);
            if n < 10 {
                sse_tool(
                    &format!("bulk_{n}"),
                    "read",
                    &format!(r#"{{"path":"chunk_{n}.txt"}}"#),
                )
            } else {
                sse_text("All 10 large chunks inspected across multiple compactions.")
            }
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    // Tight window so 10 bulky tool results force >= 2 compactions inside ONE turn.
    settings.context.window_tokens = Some(10_000);
    settings.context.compaction.threshold = 0.65;
    settings.context.compaction.target_ratio = 0.25;
    agent::prepare(&settings).unwrap();

    // Create 10 workspace files (~10 KiB each => ~2500-3000 tokens per read).
    let chunk_body = "Alpha beta gamma delta epsilon zeta eta theta iota kappa. ".repeat(180);
    for i in 0..10 {
        std::fs::write(
            fixture.workspace_file(&format!("chunk_{i}.txt")),
            format!("CHUNK {i}\n{chunk_body}\n"),
        )
        .unwrap();
    }

    let reply = agent::run_turn(&settings, "compact-multi", "Inspect chunks 0..9", false)
        .await
        .unwrap();
    assert_eq!(
        reply,
        "All 10 large chunks inspected across multiple compactions."
    );

    let comp_count = compactions_seen.load(Ordering::SeqCst);
    assert!(
        comp_count >= 2,
        "expected >=2 compactions inside single task, got {comp_count}"
    );
    assert!(protocol_checks.load(Ordering::SeqCst) >= 11);

    // Verify raw history is completely intact alongside compaction records.
    let store = Session::open(&settings.sessions, "compact-multi").unwrap();
    let idx = store.index().unwrap();
    assert!(idx.compaction_count >= 2, "{idx:?}");
    let raw_lines = std::fs::read_to_string(store.path()).unwrap();
    assert!(raw_lines.contains("Inspect chunks 0..9"));
    assert!(raw_lines.contains("CHUNK 0"));
    assert!(raw_lines.contains("CHUNK 9"));

    // Deleting the disposable index sidecar rebuilds identically.
    let before = store.load_active_context().unwrap();
    let index_path = settings.sessions.join("compact-multi.index.json");
    assert!(index_path.exists());
    std::fs::remove_file(&index_path).unwrap();
    let after = store.load_active_context().unwrap();
    assert_eq!(before.messages.len(), after.messages.len());
    assert_eq!(
        before.compaction.as_ref().map(|c| c.seq),
        after.compaction.as_ref().map(|c| c.seq)
    );
    // Active window stays much smaller than total raw message count.
    assert!(
        after.messages.len() < 20,
        "active window should remain bounded after compactions, got {}",
        after.messages.len()
    );
}

#[tokio::test]
async fn provider_overflow_error_triggers_compaction_and_recovers_for_deepseek_and_openai() {
    // --- Case A: DeepSeek HTTP 400 context_length_exceeded ---
    {
        let fixture = Fixture::new();
        let main_calls = Arc::new(AtomicUsize::new(0));
        let comp_calls = Arc::new(AtomicUsize::new(0));
        let mock = {
            let main_calls = main_calls.clone();
            let comp_calls = comp_calls.clone();
            MockServer::start(move |req| {
                if is_compaction_request(req) {
                    comp_calls.fetch_add(1, Ordering::SeqCst);
                    return sse_text("## Overflow Summary\nPreserved prior context.");
                }
                let n = main_calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    Response::json(
                        400,
                        &json!({
                            "error": {
                                "message": "This model's maximum context length is 128000 tokens.",
                                "code": "context_length_exceeded"
                            }
                        }),
                    )
                } else {
                    sse_text("DeepSeek recovered after overflow compaction!")
                }
            })
        }
        .await;

        let settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
        agent::prepare(&settings).unwrap();
        let s = Session::open(&settings.sessions, "overflow-ds").unwrap();
        for i in 0..4 {
            s.append(&[
                json!({"role":"user","content":format!("Earlier turn {i}")}),
                json!({"role":"assistant","content":format!("Earlier answer {i}")}),
            ])
            .unwrap();
        }
        drop(s);
        let reply = agent::run_turn(&settings, "overflow-ds", "Now finish", false)
            .await
            .unwrap();
        assert_eq!(reply, "DeepSeek recovered after overflow compaction!");
        assert_eq!(comp_calls.load(Ordering::SeqCst), 1);
        assert_eq!(main_calls.load(Ordering::SeqCst), 2);
    }

    // --- Case B: OpenAI Codex HTTP 400 context_length_exceeded ---
    {
        let fixture = Fixture::new();
        let main_calls = Arc::new(AtomicUsize::new(0));
        let comp_calls = Arc::new(AtomicUsize::new(0));
        let mock = {
            let main_calls = main_calls.clone();
            let comp_calls = comp_calls.clone();
            MockServer::start(move |req| {
                let parsed = body(req);
                let is_comp = parsed["instructions"]
                    .as_str()
                    .is_some_and(|s| s.contains("runtime Context Compaction"));
                if is_comp {
                    comp_calls.fetch_add(1, Ordering::SeqCst);
                    return Response::sse(&[
                        &sse_data(&json!({"type":"response.output_text.delta","delta":"## OpenAI Compacted"})),
                        &sse_data(&json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"## OpenAI Compacted"}]}]}})),
                    ]);
                }
                let n = main_calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    Response::json(
                        400,
                        &json!({
                            "error": {
                                "code": "context_length_exceeded",
                                "message": "Your input exceeds the context window of this model."
                            }
                        }),
                    )
                } else {
                    Response::sse(&[
                        &sse_data(&json!({"type":"response.output_text.delta","delta":"OpenAI recovered!"})),
                        &sse_data(&json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"OpenAI recovered!"}]}]}})),
                    ])
                }
            })
        }
        .await;

        let mut settings = fixture.settings(&mock.url, "openai", "gpt-5.4");
        settings.deepseek_key = None;
        let creds = settings.credentials_dir.as_ref().unwrap();
        std::fs::create_dir_all(creds).unwrap();
        // Seed a non-expired OpenAI Codex credential file.
        let jwt_payload = base64_url_encode(
            r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"acct_test"}}"#,
        );
        let token = format!("eyJhbGciOiJub25lIn0.{jwt_payload}.sig");
        std::fs::write(
            creds.join("openai.json"),
            serde_json::to_vec(&json!({
                "access_token": token,
                "refresh_token": "ref_tok",
                "expires_at": 4_102_444_800_000u64,
                "account_id": "acct_test"
            }))
            .unwrap(),
        )
        .unwrap();

        agent::prepare(&settings).unwrap();
        let s = Session::open(&settings.sessions, "overflow-oa").unwrap();
        for i in 0..4 {
            s.append(&[
                json!({"role":"user","content":format!("Earlier OA {i}")}),
                json!({"role":"assistant","content":format!("Earlier OA reply {i}")}),
            ])
            .unwrap();
        }
        drop(s);
        let reply = agent::run_turn(&settings, "overflow-oa", "Proceed", false)
            .await
            .unwrap();
        assert_eq!(reply, "OpenAI recovered!");
        assert_eq!(comp_calls.load(Ordering::SeqCst), 1);
        assert_eq!(main_calls.load(Ordering::SeqCst), 2);
    }
}

fn base64_url_encode(input: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(input.as_bytes())
}

#[tokio::test]
async fn compaction_failure_does_not_corrupt_session_and_unrecoverable_overflow_marks_blocked() {
    // Part 1: Proactive compaction fails (HTTP 500), main call still works -> session untouched.
    {
        let fixture = Fixture::new();
        let mock = MockServer::start(move |req| {
            if is_compaction_request(req) {
                return Response::json(500, &json!({"error":{"message":"compactor down"}}));
            }
            sse_text("Continued despite compaction error.")
        })
        .await;

        let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
        // Size history above trigger (75% of 14744 usable = ~11058) yet safely below usable window (14744)
        // so proactive compaction triggers and fails (HTTP 500), while main request still fits.
        settings.context.window_tokens = Some(20_000);
        agent::prepare(&settings).unwrap();
        let s = Session::open(&settings.sessions, "comp-fail-ok").unwrap();
        let filler = "History padding text. ".repeat(230);
        for i in 0..3 {
            s.append(&[
                json!({"role":"user","content":format!("U{i} {filler}")}),
                json!({"role":"assistant","content":format!("A{i} {filler}")}),
            ])
            .unwrap();
        }
        drop(s);
        let reply = agent::run_turn(&settings, "comp-fail-ok", "Keep going", false)
            .await
            .unwrap();
        assert_eq!(reply, "Continued despite compaction error.");
        let s = Session::open(&settings.sessions, "comp-fail-ok").unwrap();
        let idx = s.index().unwrap();
        assert_eq!(
            idx.compaction_count, 0,
            "failed compaction must not write record"
        );
    }

    // Part 2: Main overflows AND compactor fails -> task marked Blocked with reason, session intact.
    {
        let fixture = Fixture::new();
        let mock = MockServer::start(move |req| {
            if is_compaction_request(req) {
                return Response::json(500, &json!({"error":{"message":"compactor offline"}}));
            }
            Response::json(
                400,
                &json!({"error":{"code":"context_length_exceeded","message":"context overflow"}}),
            )
        })
        .await;

        let settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
        agent::prepare(&settings).unwrap();
        let s = Session::open(&settings.sessions, "comp-fail-block").unwrap();
        s.append(&[
            json!({"role":"user","content":"Important earlier data"}),
            json!({"role":"assistant","content":"Noted"}),
        ])
        .unwrap();
        let s_path = s.path().to_path_buf();
        drop(s);
        let err = agent::run_turn(&settings, "comp-fail-block", "Trigger overflow", false)
            .await
            .unwrap_err();
        assert!(
            err.to_string().to_ascii_lowercase().contains("overflow")
                || err.to_string().to_ascii_lowercase().contains("compaction")
                || err.to_string().to_ascii_lowercase().contains("blocked"),
            "unexpected error: {err}"
        );
        let rec = task::load(&settings.home, "comp-fail-block")
            .unwrap()
            .expect("blocked task record");
        assert_eq!(rec.phase, TaskPhase::Blocked);
        assert!(rec.blocked_reason.is_some());
        let raw = std::fs::read_to_string(&s_path).unwrap();
        assert!(raw.contains("Important earlier data"));
    }
}

#[tokio::test]
async fn independent_compaction_model_is_used_when_configured() {
    let fixture = Fixture::new();
    let seen_comp_model = Arc::new(std::sync::Mutex::new(String::new()));
    let seen_main_model = Arc::new(std::sync::Mutex::new(String::new()));

    let mock = {
        let seen_comp_model = seen_comp_model.clone();
        let seen_main_model = seen_main_model.clone();
        MockServer::start(move |req| {
            let parsed = body(req);
            let model = parsed["model"].as_str().unwrap_or("").to_owned();
            if is_compaction_request(req) {
                assert!(
                    parsed.get("tools").is_none(),
                    "compaction call must be tool-free"
                );
                *seen_comp_model.lock().unwrap() = model;
                return sse_text("## Compacted by mini model");
            }
            assert!(
                parsed.get("tools").is_some(),
                "main call must include tools"
            );
            *seen_main_model.lock().unwrap() = model;
            sse_text("Done with heavy model.")
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-reasoner");
    settings.context.window_tokens = Some(10_000);
    settings.context.compaction.provider = Some("deepseek".to_owned());
    settings.context.compaction.model = Some("deepseek-chat".to_owned());
    agent::prepare(&settings).unwrap();

    let s = Session::open(&settings.sessions, "indep-model").unwrap();
    let filler = "Long context filler words. ".repeat(650);
    for i in 0..3 {
        s.append(&[
            json!({"role":"user","content":format!("Turn {i}: {filler}")}),
            json!({"role":"assistant","content":format!("Reply {i}: {filler}")}),
        ])
        .unwrap();
    }
    drop(s);

    let reply = agent::run_turn(&settings, "indep-model", "Finish up", false)
        .await
        .unwrap();
    assert_eq!(reply, "Done with heavy model.");
    assert_eq!(*seen_comp_model.lock().unwrap(), "deepseek-chat");
    assert_eq!(*seen_main_model.lock().unwrap(), "deepseek-reasoner");
}

#[tokio::test]
async fn dreaming_shares_compaction_engine_without_premature_checkpoint_advance() {
    let fixture = Fixture::new();
    let dream_step = Arc::new(AtomicUsize::new(0));
    let comp_calls = Arc::new(AtomicUsize::new(0));
    let fail_after_compaction = Arc::new(std::sync::atomic::AtomicBool::new(true));

    let mock = {
        let dream_step = dream_step.clone();
        let comp_calls = comp_calls.clone();
        let fail_after_compaction = fail_after_compaction.clone();
        MockServer::start(move |req| {
            if is_compaction_request(req) {
                comp_calls.fetch_add(1, Ordering::SeqCst);
                return sse_text("## Dream Compaction\nRetained active consolidation state.");
            }
            let n = dream_step.fetch_add(1, Ordering::SeqCst);
            if n < 5 {
                sse_tool(&format!("dr_{n}"), "read", r#"{"path":"big_note.md"}"#)
            } else if fail_after_compaction.load(Ordering::SeqCst) {
                Response::json(
                    400,
                    &json!({"error":{"message":"simulated mid-dream error"}}),
                )
            } else {
                sse_text("Dream consolidated successfully.")
            }
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    settings.context.window_tokens = Some(10_000);
    settings.context.compaction.threshold = 0.65;
    settings.context.compaction.target_ratio = 0.25;
    agent::prepare(&settings).unwrap();

    // Large workspace note so 5 reads inside Dreaming trigger shared Compaction.
    std::fs::write(
        fixture.workspace_file("big_note.md"),
        "Knowledge record details for Dreaming inspection. ".repeat(220),
    )
    .unwrap();
    let s = Session::open(&settings.sessions, "dream-exp").unwrap();
    s.append(&[
        json!({"role":"user","content":"Remember this architecture insight"}),
        json!({"role":"assistant","content":"Noted"}),
    ])
    .unwrap();

    // Run 1: Compaction happens during Dreaming, then Dreaming fails BEFORE page commits.
    let activity = Activity::new();
    let failed_report = dream::run_once(
        &settings,
        &activity,
        dream::Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        failed_report.status,
        dream::Status::Failed,
        "expected simulated Dreaming failure: {failed_report:?}"
    );
    assert!(
        comp_calls.load(Ordering::SeqCst) >= 1,
        "Dreaming should have triggered shared Compaction"
    );
    let ckpt = dream::load(&settings.home).unwrap();
    assert!(
        ckpt.positions.is_empty(),
        "Compaction inside a failed Dreaming run must NOT advance dream checkpoint: {ckpt:?}"
    );

    // Run 2: Succeeds cleanly and advances checkpoint.
    fail_after_compaction.store(false, Ordering::SeqCst);
    dream_step.store(0, Ordering::SeqCst);
    let report = dream::run_once(
        &settings,
        &activity,
        dream::Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, dream::Status::Completed);
    let ckpt2 = dream::load(&settings.home).unwrap();
    assert!(!ckpt2.positions.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_compact_cli_and_status_json_work() {
    let mock = MockServer::start(move |req| {
        if is_compaction_request(req) {
            return sse_text("## Manual Compaction Summary\nAll important decisions preserved.");
        }
        sse_text("unused")
    })
    .await;

    let cli = CliEnv::new();
    let state_sessions = cli.path("workspace/sessions");
    std::fs::create_dir_all(&state_sessions).unwrap();
    std::fs::create_dir_all(cli.path("config/nico-agents")).unwrap();
    std::fs::create_dir_all(cli.path("data/nico-agents/credentials")).unwrap();
    std::fs::write(
        cli.path("data/nico-agents/credentials/deepseek.key"),
        "test-key",
    )
    .unwrap();
    std::fs::write(
        cli.path("config/nico-agents/config.toml"),
        format!(
            "provider = \"deepseek\"\nmodel = \"deepseek-chat\"\ndeepseek_base = \"{}\"\n",
            mock.url
        ),
    )
    .unwrap();

    let s = Session::open(&state_sessions, "manual-cli").unwrap();
    for i in 0..4 {
        s.append(&[
            json!({"role":"user","content":format!("Message {i} with context")}),
            json!({"role":"assistant","content":format!("Reply {i} with details")}),
        ])
        .unwrap();
    }
    drop(s);

    let (ok, stdout, stderr) = cli.run(&["compact", "manual-cli"], &[]);
    assert!(ok, "nico compact failed: stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("manual-cli"), "{stdout}");

    let (ok2, json_out, stderr2) = cli.run(&["compact", "manual-cli", "--status", "--json"], &[]);
    assert!(ok2, "nico compact --status --json failed: {stderr2}");
    let parsed: Value = serde_json::from_str(&json_out).expect("valid JSON");
    assert_eq!(parsed["session"].as_str(), Some("manual-cli"));
    assert_eq!(parsed["compactions"].as_u64(), Some(1));
    assert!(parsed["active_tokens"].as_u64().unwrap_or(0) > 0);
}

// =========================================================================
// 3. Daily Lifecycle (scheduled rotation, busy defer, user interrupt, multi-day,
//    idempotency, DST, Dreaming disabled)
// =========================================================================

#[tokio::test]
async fn daily_rotation_completes_on_schedule_archives_session_and_is_idempotent() {
    let fixture = Fixture::new();
    let dream_runs = Arc::new(AtomicUsize::new(0));
    let mock = {
        let dream_runs = dream_runs.clone();
        MockServer::start(move |_| {
            dream_runs.fetch_add(1, Ordering::SeqCst);
            sse_text("Consolidated yesterday's session.")
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    settings.dream.schedule = "04:00".to_owned();
    settings.dream.timezone = "+08:00".to_owned();
    settings.dream.idle_secs = 0;
    agent::prepare(&settings).unwrap();

    // 2026-06-15 10:00:00 +08:00 == 2026-06-15 02:00:00 UTC
    let day1_ms = 1_781_488_800_000u64;
    let clock = ManualClock::new(day1_ms);
    let activity = Activity::new();

    let sess1 = lifecycle::resolve_active_session_at(&settings, "terminal", day1_ms).unwrap();
    assert_eq!(sess1, "terminal-2026-06-15");
    let s1 = Session::open(&settings.sessions, &sess1).unwrap();
    s1.append(&[
        json!({"role":"user","content":"Worked on v0.6.0 today"}),
        json!({"role":"assistant","content":"Great progress!"}),
    ])
    .unwrap();

    // Same day before next 04:00 -> UpToDate.
    let t1 = lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
        .await
        .unwrap();
    assert_eq!(t1, lifecycle::TickOutcome::UpToDate);

    // Advance to 2026-06-16 04:05:00 +08:00 (2026-06-15 20:05:00 UTC).
    let day2_ms = day1_ms + 18 * 3600 * 1000 + 5 * 60 * 1000;
    clock.set(day2_ms);

    let t2 = lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
        .await
        .unwrap();
    match t2 {
        lifecycle::TickOutcome::Rotated {
            day,
            archived_sessions,
            dream_status,
        } => {
            assert_eq!(day, "2026-06-16");
            assert_eq!(archived_sessions, 1);
            assert_eq!(dream_status, Some(dream::Status::Completed));
        }
        other => panic!("expected Rotated, got {other:?}"),
    }
    assert_eq!(dream_runs.load(Ordering::SeqCst), 1);

    // Old session archived under sessions/archive/2026-06-15/ and new session active.
    assert!(
        settings
            .sessions
            .join("archive/2026-06-15/terminal-2026-06-15.jsonl")
            .is_file()
    );
    assert!(!settings.sessions.join("terminal-2026-06-15.jsonl").exists());
    let sess2 = lifecycle::resolve_active_session_at(&settings, "terminal", day2_ms).unwrap();
    assert_eq!(sess2, "terminal-2026-06-16");

    // Re-running on same day OR after backward clock jump is strictly idempotent.
    clock.set(day2_ms + 3600 * 1000);
    assert_eq!(
        lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
            .await
            .unwrap(),
        lifecycle::TickOutcome::UpToDate
    );
    clock.set(day1_ms + 12 * 3600 * 1000); // backward jump
    assert_eq!(
        lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
            .await
            .unwrap(),
        lifecycle::TickOutcome::UpToDate
    );
    assert_eq!(dream_runs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn daily_rotation_defers_while_task_is_running_and_completes_after_safe_boundary() {
    let fixture = Fixture::new();
    let mock = MockServer::start(move |_| sse_text("Dream complete.")).await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    settings.dream.schedule = "04:00".to_owned();
    settings.dream.timezone = "UTC".to_owned();
    settings.dream.idle_secs = 0;
    agent::prepare(&settings).unwrap();

    let day1_ms = 1_781_517_600_000u64; // 2026-06-15 10:00 UTC
    let day2_ms = day1_ms + 19 * 3600 * 1000; // 2026-06-16 05:00 UTC
    let clock = ManualClock::new(day1_ms);
    let activity = Activity::new();

    let sess1 = lifecycle::resolve_active_session_at(&settings, "terminal", day1_ms).unwrap();
    Session::open(&settings.sessions, &sess1)
        .unwrap()
        .append(&[json!({"role":"user","content":"Active long task"})])
        .unwrap();

    // Simulate active user task at 05:00 next day.
    clock.set(day2_ms);
    let busy_guard = activity.enter();
    let deferred = lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
        .await
        .unwrap();
    assert_eq!(
        deferred,
        lifecycle::TickOutcome::DeferredBusy {
            pending_day: "2026-06-16".to_owned()
        }
    );
    // Rotation is marked pending, but active session is NOT disturbed while busy.
    let st = lifecycle::load(&settings.home).unwrap();
    assert!(st.is_rotation_pending());
    assert!(settings.sessions.join(format!("{sess1}.jsonl")).is_file());

    // Task reaches safe boundary -> next tick completes rotation cleanly.
    drop(busy_guard);
    let done = lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
        .await
        .unwrap();
    assert!(matches!(done, lifecycle::TickOutcome::Rotated { .. }));
    assert!(
        !lifecycle::load(&settings.home)
            .unwrap()
            .is_rotation_pending()
    );
}

#[tokio::test]
async fn dreaming_interrupted_by_user_message_preserves_progress_and_resumes_rotation() {
    let fixture = Fixture::new();
    let activity = Activity::new();
    let page_calls = Arc::new(AtomicUsize::new(0));
    let interrupt_armed = Arc::new(std::sync::atomic::AtomicBool::new(true));

    let mock = {
        let activity = activity.clone();
        let page_calls = page_calls.clone();
        let interrupt_armed = interrupt_armed.clone();
        MockServer::start(move |_| {
            let n = page_calls.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                // Page 1 finishes and commits cleanly.
                sse_text("Page 1 consolidated.")
            } else if n == 1 && interrupt_armed.swap(false, Ordering::SeqCst) {
                // While page 2 is starting, user sends a message -> poke activity!
                activity.poke();
                Response {
                    status: 200,
                    content_type: "text/event-stream".into(),
                    headers: Vec::new(),
                    chunks: vec![
                        sse_data(&json!({"choices":[{"delta":{"content":"slow"}}]})).into_bytes(),
                        "data: [DONE]\n\n".as_bytes().to_vec(),
                    ],
                    delay_before: Duration::from_secs(2),
                    delay_between: Duration::ZERO,
                }
            } else {
                sse_text("Page 2 consolidated after resume.")
            }
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    settings.dream.schedule = "04:00".to_owned();
    settings.dream.timezone = "UTC".to_owned();
    settings.dream.idle_secs = 0;
    settings.dream.experience_page_bytes = 512;
    agent::prepare(&settings).unwrap();

    let day1_ms = 1_781_517_600_000u64;
    let day2_ms = day1_ms + 19 * 3600 * 1000;
    let clock = ManualClock::new(day1_ms);

    let sess1 = lifecycle::resolve_active_session_at(&settings, "terminal", day1_ms).unwrap();
    let s1 = Session::open(&settings.sessions, &sess1).unwrap();
    let pad = "x".repeat(300);
    for i in 0..4 {
        s1.append(&[json!({"role":"user","content":format!("Entry {i} {pad}")})])
            .unwrap();
    }

    clock.set(day2_ms);
    let outcome = lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
        .await
        .unwrap();
    assert_eq!(
        outcome,
        lifecycle::TickOutcome::YieldedToUser {
            pending_day: "2026-06-16".to_owned()
        }
    );
    // Page 1 checkpoint MUST be preserved, AND rotation MUST remain pending.
    let ckpt_mid = dream::load(&settings.home).unwrap();
    assert!(
        !ckpt_mid.positions.is_empty(),
        "page 1 progress should remain committed after yield on page 2"
    );
    let first_offset = ckpt_mid.positions.values().next().unwrap().bytes;
    assert!(
        lifecycle::load(&settings.home)
            .unwrap()
            .is_rotation_pending()
    );

    // Once user is idle again, next tick resumes remaining pages and finishes rotation.
    let final_outcome = lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
        .await
        .unwrap();
    assert!(matches!(
        final_outcome,
        lifecycle::TickOutcome::Rotated { .. }
    ));
    let ckpt_end = dream::load(&settings.home).unwrap();
    let final_offset = ckpt_end.positions.values().next().unwrap().bytes;
    assert!(final_offset > first_offset);
    assert!(
        !lifecycle::load(&settings.home)
            .unwrap()
            .is_rotation_pending()
    );
}

#[tokio::test]
async fn missed_multi_day_outage_consolidates_once_in_single_pass() {
    let fixture = Fixture::new();
    let dream_calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let dream_calls = dream_calls.clone();
        MockServer::start(move |_| {
            dream_calls.fetch_add(1, Ordering::SeqCst);
            sse_text("Merged multi-day backlog in one pass.")
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    settings.dream.schedule = "04:00".to_owned();
    settings.dream.timezone = "UTC".to_owned();
    settings.dream.idle_secs = 0;
    agent::prepare(&settings).unwrap();

    // Seed daily state as last completed 5 days ago.
    lifecycle::save(
        &settings.home,
        &lifecycle::DailyState {
            active_logical_day: Some("2026-06-10".to_owned()),
            last_completed_day: Some("2026-06-10".to_owned()),
            active_sessions: [("terminal".to_owned(), "terminal-2026-06-10".to_owned())]
                .into_iter()
                .collect(),
            ..Default::default()
        },
    )
    .unwrap();
    Session::open(&settings.sessions, "terminal-2026-06-10")
        .unwrap()
        .append(&[json!({"role":"user","content":"Before VPS outage"})])
        .unwrap();

    // Wake up 5 days later on 2026-06-15 09:00 UTC.
    let wake_ms = 1_781_514_000_000u64;
    let clock = ManualClock::new(wake_ms);
    let activity = Activity::new();

    let out = lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
        .await
        .unwrap();
    assert!(matches!(
        out,
        lifecycle::TickOutcome::Rotated { ref day, .. } if day == "2026-06-15"
    ));
    assert_eq!(
        dream_calls.load(Ordering::SeqCst),
        1,
        "multi-day outage must run ONE merged pass, not 5 empty runs"
    );
    assert_eq!(
        lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
            .await
            .unwrap(),
        lifecycle::TickOutcome::UpToDate
    );
}

#[tokio::test]
async fn dream_disabled_rotates_and_archives_without_advancing_dream_checkpoint() {
    let fixture = Fixture::new();
    let model_calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let model_calls = model_calls.clone();
        MockServer::start(move |_| {
            model_calls.fetch_add(1, Ordering::SeqCst);
            sse_text("should never be called")
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    settings.dream.enabled = false;
    settings.dream.schedule = "04:00".to_owned();
    settings.dream.timezone = "UTC".to_owned();
    settings.dream.idle_secs = 0;
    agent::prepare(&settings).unwrap();

    let day1_ms = 1_781_517_600_000u64;
    let day2_ms = day1_ms + 19 * 3600 * 1000;
    let clock = ManualClock::new(day1_ms);
    let activity = Activity::new();

    let sess1 = lifecycle::resolve_active_session_at(&settings, "terminal", day1_ms).unwrap();
    Session::open(&settings.sessions, &sess1)
        .unwrap()
        .append(&[json!({"role":"user","content":"Unprocessed experience"})])
        .unwrap();

    clock.set(day2_ms);
    let out = lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
        .await
        .unwrap();
    match out {
        lifecycle::TickOutcome::Rotated {
            archived_sessions,
            dream_status,
            ..
        } => {
            assert_eq!(archived_sessions, 1);
            assert_eq!(dream_status, None);
        }
        other => panic!("expected Rotated with dream_status=None, got {other:?}"),
    }
    assert_eq!(model_calls.load(Ordering::SeqCst), 0);
    assert!(
        settings
            .sessions
            .join("archive/2026-06-15/terminal-2026-06-15.jsonl")
            .is_file()
    );
    // Dreaming checkpoint MUST remain empty so unprocessed experience is NOT marked consolidated.
    assert!(dream::load(&settings.home).unwrap().positions.is_empty());
}

#[test]
fn dst_spring_forward_and_fall_back_boundaries_schedule_cleanly() {
    if !std::path::Path::new("/usr/share/zoneinfo/America/New_York").is_file() {
        return;
    }
    let tz = TimeZone::resolve("America/New_York").unwrap();

    // Spring-forward gap: 2026-03-08 clocks jump 02:00 EST -> 03:00 EDT.
    // Schedule 02:30 falls inside the missing hour and must resolve cleanly to >= 03:00 EDT.
    let sched_gap = DailyTime::parse("02:30").unwrap();
    // 2026-03-08 06:00:00 UTC == 01:00 EST (before spring-forward).
    let before_gap_ms = 1_772_949_600_000u64;
    let next_gap = tz.next_rotation_utc_ms(before_gap_ms, sched_gap);
    assert!(next_gap > before_gap_ms);
    let day_before = tz.logical_day(before_gap_ms, sched_gap).format();
    let day_at_next = tz.logical_day(next_gap, sched_gap).format();
    assert_eq!(day_before, "2026-03-07");
    assert_eq!(day_at_next, "2026-03-08");
    // Advancing 1ms past next_gap schedules strictly next day (2026-03-09).
    let following_gap = tz.next_rotation_utc_ms(next_gap + 1, sched_gap);
    assert_eq!(
        tz.logical_day(following_gap, sched_gap).format(),
        "2026-03-09"
    );

    // Fall-back overlap: 2026-11-01 clocks repeat 01:00..02:00.
    // Schedule 01:30 must fire ONCE (earliest occurrence) and then advance to 2026-11-02.
    let sched_overlap = DailyTime::parse("01:30").unwrap();
    // 2026-11-01 05:00:00 UTC == 01:00 EDT (first 01:00).
    let before_overlap_ms = 1_793_509_200_000u64;
    let first_fire = tz.next_rotation_utc_ms(before_overlap_ms, sched_overlap);
    assert_eq!(
        tz.logical_day(first_fire, sched_overlap).format(),
        "2026-11-01"
    );
    let second_fire = tz.next_rotation_utc_ms(first_fire + 1, sched_overlap);
    assert_eq!(
        tz.logical_day(second_fire, sched_overlap).format(),
        "2026-11-02",
        "fall-back ambiguous hour must not double-fire on 2026-11-01"
    );
}

// =========================================================================
// 4. Crash Recovery, Side-Effect Protection, Cancellation & Legacy Migration
// =========================================================================

#[tokio::test]
async fn crash_recovery_handles_model_pending_finished_compaction_and_side_effect_guard() {
    let fixture = Fixture::new();
    let mock = MockServer::start(move |_| sse_text("Resumed and completed.")).await;
    let settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    agent::prepare(&settings).unwrap();
    std::fs::write(fixture.workspace_file("safe.txt"), "safe content").unwrap();

    // (a) Crash during CallingModel -> resumes cleanly.
    {
        let sess = "crash-model";
        let store = Session::open(&settings.sessions, sess).unwrap();
        store
            .append_message(&json!({"role":"user","content":"Hello"}), None)
            .unwrap();
        let rec = TaskRecord::new(sess, "awake", "Hello", "deepseek", "deepseek-chat");
        task::save(&settings.home, &rec).unwrap();
        assert!(matches!(
            task::inspect_recovery(&settings.home, &store, sess).unwrap(),
            RecoveryPlan::ResumeFromModelCall(_)
        ));
        drop(store);
        let report = agent::resume_session_task(
            &settings,
            Mode::Awake,
            &settings.sessions,
            sess,
            false,
            RunOptions::awake(),
        )
        .await
        .unwrap();
        assert_eq!(report.reply, "Resumed and completed.");
        assert_eq!(
            task::load(&settings.home, sess).unwrap().unwrap().phase,
            TaskPhase::Completed
        );
    }

    // (b) Crash before tool execution (Pending `read`) -> executes pending tool and finishes.
    {
        let sess = "crash-before-tool";
        let store = Session::open(&settings.sessions, sess).unwrap();
        store
            .append_message(&json!({"role":"user","content":"Read safe.txt"}), None)
            .unwrap();
        store
            .append_message(
                &json!({
                    "role":"assistant",
                    "content":"",
                    "tool_calls":[{"id":"c_pend","type":"function","function":{"name":"read","arguments":"{\"path\":\"safe.txt\"}"}}]
                }),
                None,
            )
            .unwrap();
        let mut rec = TaskRecord::new(sess, "awake", "Read safe.txt", "deepseek", "deepseek-chat");
        rec.phase = TaskPhase::ExecutingTool;
        rec.pending_tools = vec![ToolStep {
            call_id: "c_pend".into(),
            name: "read".into(),
            arguments: r#"{"path":"safe.txt"}"#.into(),
            side_effect: ToolSideEffect::ReadOnly,
            status: ToolCallStatus::Pending,
            started_ms: 0,
            finished_ms: 0,
        }];
        task::save(&settings.home, &rec).unwrap();
        let plan = task::inspect_recovery(&settings.home, &store, sess).unwrap();
        assert!(matches!(
            plan,
            RecoveryPlan::ResumeToolBatch { ref runnable_calls, .. } if runnable_calls.len() == 1
        ));
        let sess_path = store.path().to_path_buf();
        drop(store);
        let report = agent::resume_session_task(
            &settings,
            Mode::Awake,
            &settings.sessions,
            sess,
            false,
            RunOptions::awake(),
        )
        .await
        .unwrap();
        assert_eq!(report.reply, "Resumed and completed.");
        let raw = std::fs::read_to_string(&sess_path).unwrap();
        assert!(raw.contains("safe content"));
    }

    // (c) Crash AFTER side-effectful `bash` finished in `.tools.jsonl` BEFORE `.jsonl` append
    //     -> replays recorded result WITHOUT re-executing the command!
    {
        let sess = "crash-after-tool";
        let marker = fixture.path("side_effect_counter.txt");
        let cmd_arg = format!(r#"{{"command":"echo ran >> '{}'"}}"#, marker.display());
        let store = Session::open(&settings.sessions, sess).unwrap();
        store
            .append_message(&json!({"role":"user","content":"Deploy once"}), None)
            .unwrap();
        store
            .append_message(
                &json!({
                    "role":"assistant",
                    "content":"",
                    "tool_calls":[{"id":"c_done","type":"function","function":{"name":"bash","arguments":cmd_arg}}]
                }),
                None,
            )
            .unwrap();
        // Record finish event in `.tools.jsonl` as if bash already completed before crash.
        let tools_log = store.path().with_extension("tools.jsonl");
        std::fs::write(
            &tools_log,
            format!(
                "{}\n",
                serde_json::to_string(&json!({
                    "state":"finished",
                    "call_id":"c_done",
                    "tool":"bash",
                    "is_error":false,
                    "result":"deployed-once-ok"
                }))
                .unwrap()
            ),
        )
        .unwrap();
        let mut rec = TaskRecord::new(sess, "awake", "Deploy once", "deepseek", "deepseek-chat");
        rec.phase = TaskPhase::ExecutingTool;
        rec.pending_tools = vec![ToolStep {
            call_id: "c_done".into(),
            name: "bash".into(),
            arguments: cmd_arg,
            side_effect: ToolSideEffect::External,
            status: ToolCallStatus::InFlight,
            started_ms: 100,
            finished_ms: 0,
        }];
        task::save(&settings.home, &rec).unwrap();

        let plan = task::inspect_recovery(&settings.home, &store, sess).unwrap();
        assert!(matches!(
            plan,
            RecoveryPlan::ResumeToolBatch { ref recovered_results, ref runnable_calls, .. }
            if recovered_results.len() == 1 && runnable_calls.is_empty()
        ));
        let sess_path = store.path().to_path_buf();
        drop(store);
        let report = agent::resume_session_task(
            &settings,
            Mode::Awake,
            &settings.sessions,
            sess,
            false,
            RunOptions::awake(),
        )
        .await
        .unwrap();
        assert_eq!(report.reply, "Resumed and completed.");
        assert!(
            !marker.exists(),
            "finished bash command must NEVER be re-executed on recovery!"
        );
        let raw = std::fs::read_to_string(&sess_path).unwrap();
        assert!(raw.contains("deployed-once-ok"));
    }

    // (d) Crash during Compacting -> resumes cleanly.
    {
        let sess = "crash-compacting";
        let store = Session::open(&settings.sessions, sess).unwrap();
        store
            .append_message(&json!({"role":"user","content":"Keep working"}), None)
            .unwrap();
        let mut rec = TaskRecord::new(sess, "awake", "Keep working", "deepseek", "deepseek-chat");
        rec.phase = TaskPhase::Compacting;
        task::save(&settings.home, &rec).unwrap();
        assert!(matches!(
            task::inspect_recovery(&settings.home, &store, sess).unwrap(),
            RecoveryPlan::ResumeFromModelCall(_)
        ));
        drop(store);
        let report = agent::resume_session_task(
            &settings,
            Mode::Awake,
            &settings.sessions,
            sess,
            false,
            RunOptions::awake(),
        )
        .await
        .unwrap();
        assert_eq!(report.reply, "Resumed and completed.");
    }

    // (e) Crash mid-flight inside side-effectful `bash` with NO finish event
    //     -> BlockedNeedsConfirmation; NEVER blindly re-executed!
    {
        let sess = "crash-inflight-external";
        let marker = fixture.path("must_not_run.txt");
        let cmd_arg = format!(r#"{{"command":"echo danger >> '{}'"}}"#, marker.display());
        let store = Session::open(&settings.sessions, sess).unwrap();
        store
            .append_message(&json!({"role":"user","content":"Charge card"}), None)
            .unwrap();
        store
            .append_message(
                &json!({
                    "role":"assistant",
                    "content":"",
                    "tool_calls":[{"id":"c_unk","type":"function","function":{"name":"bash","arguments":cmd_arg}}]
                }),
                None,
            )
            .unwrap();
        let mut rec = TaskRecord::new(sess, "awake", "Charge card", "deepseek", "deepseek-chat");
        rec.phase = TaskPhase::ExecutingTool;
        rec.pending_tools = vec![ToolStep {
            call_id: "c_unk".into(),
            name: "bash".into(),
            arguments: cmd_arg,
            side_effect: ToolSideEffect::External,
            status: ToolCallStatus::InFlight,
            started_ms: 100,
            finished_ms: 0,
        }];
        task::save(&settings.home, &rec).unwrap();

        assert!(matches!(
            task::inspect_recovery(&settings.home, &store, sess).unwrap(),
            RecoveryPlan::BlockedNeedsConfirmation { ref unknown_calls, .. } if unknown_calls.len() == 1
        ));
        drop(store);
        let err = agent::resume_session_task(
            &settings,
            Mode::Awake,
            &settings.sessions,
            sess,
            false,
            RunOptions::awake(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("bash"), "{err}");
        assert!(
            !marker.exists(),
            "in-flight external tool with unknown outcome MUST NOT be blindly re-executed"
        );
        let persisted = task::load(&settings.home, sess).unwrap().unwrap();
        assert_eq!(persisted.phase, TaskPhase::Blocked);
        assert!(persisted.needs_confirmation);
    }
}

#[tokio::test]
async fn crash_during_rotation_closing_or_archiving_recovers_idempotently() {
    let fixture = Fixture::new();
    let mock = MockServer::start(move |_| sse_text("Recovered Dreaming.")).await;
    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    settings.dream.schedule = "04:00".to_owned();
    settings.dream.timezone = "UTC".to_owned();
    settings.dream.idle_secs = 0;
    agent::prepare(&settings).unwrap();

    // Seed a session and simulate a crash right after ClosingSession persisted state.
    Session::open(&settings.sessions, "terminal-2026-06-15")
        .unwrap()
        .append(&[json!({"role":"user","content":"Before crash"})])
        .unwrap();
    lifecycle::save(
        &settings.home,
        &lifecycle::DailyState {
            active_logical_day: Some("2026-06-15".to_owned()),
            last_completed_day: Some("2026-06-15".to_owned()),
            rotation_phase: lifecycle::RotationPhase::Archiving,
            pending_day: Some("2026-06-16".to_owned()),
            active_sessions: [("terminal".to_owned(), "terminal-2026-06-15".to_owned())]
                .into_iter()
                .collect(),
            closing_sessions: vec![lifecycle::SealedSession {
                base_key: "terminal".to_owned(),
                session_id: "terminal-2026-06-15".to_owned(),
                logical_day: "2026-06-15".to_owned(),
            }],
            ..Default::default()
        },
    )
    .unwrap();

    let clock = ManualClock::new(1_781_586_000_000u64); // 2026-06-16 05:00 UTC
    let activity = Activity::new();
    let outcome = lifecycle::tick_daily_lifecycle(&settings, &activity, &clock)
        .await
        .unwrap();
    assert!(matches!(outcome, lifecycle::TickOutcome::Rotated { .. }));
    assert!(
        settings
            .sessions
            .join("archive/2026-06-15/terminal-2026-06-15.jsonl")
            .is_file()
    );
    assert!(
        !lifecycle::load(&settings.home)
            .unwrap()
            .is_rotation_pending()
    );
}

#[tokio::test]
async fn cross_process_task_cancel_stops_long_running_task() {
    let fixture = Fixture::new();
    let step = Arc::new(AtomicUsize::new(0));
    let home = fixture.path("state");
    let mock = {
        let step = step.clone();
        let home = home.clone();
        MockServer::start(move |_| {
            let n = step.fetch_add(1, Ordering::SeqCst);
            if n == 3 {
                // Request cross-process cancellation on step 3 (identical to `nico task cancel`).
                task::request_cancel(&home, Some("cancel-me")).unwrap();
            }
            sse_tool(&format!("c_{n}"), "read", r#"{"path":"note.txt"}"#)
        })
    }
    .await;

    let settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    agent::prepare(&settings).unwrap();
    std::fs::write(fixture.workspace_file("note.txt"), "hello").unwrap();

    let err = agent::run_turn(&settings, "cancel-me", "Loop until cancelled", false)
        .await
        .unwrap_err();
    assert!(
        err.downcast_ref::<RunCancelled>().is_some()
            || err.to_string().to_ascii_lowercase().contains("cancel"),
        "expected cancellation error, got: {err}"
    );
    assert!(
        step.load(Ordering::SeqCst) <= 6,
        "task did not stop promptly after cancel request"
    );
    let rec = task::load(&settings.home, "cancel-me")
        .unwrap()
        .expect("task record");
    assert_eq!(rec.phase, TaskPhase::Cancelled);
}

#[tokio::test]
async fn legacy_v050_config_and_sessions_migrate_and_cli_works_in_four_languages() {
    let cli = CliEnv::new();
    let cfg_dir = cli.path("config/nico-agents");
    let sessions_dir = cli.path("workspace/sessions");
    let creds_dir = cli.path("data/nico-agents/credentials");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::create_dir_all(&sessions_dir).unwrap();
    std::fs::create_dir_all(&creds_dir).unwrap();
    std::fs::write(creds_dir.join("deepseek.key"), "test-key").unwrap();

    // Write a v0.5.0 config containing deprecated execution-cap fields + legacy interval.
    let legacy_toml = r#"
provider = "deepseek"
model = "deepseek-chat"

[dream]
enabled = true
interval_secs = 3600
idle_secs = 120
max_model_calls = 4
max_tool_calls = 6
run_timeout_secs = 60
experience_bytes = 32768
"#;
    let cfg_path = cfg_dir.join("config.toml");
    std::fs::write(&cfg_path, legacy_toml).unwrap();

    // Verify Config parser loads cleanly, records deprecated keys, and migrates experience_bytes.
    let parsed = config::Config::parse_text(&cfg_path, legacy_toml).unwrap();
    assert_eq!(parsed.dream.experience_page_bytes, 32768);
    assert!(
        parsed
            .deprecated_keys
            .contains(&"dream.interval_secs".to_owned())
    );
    assert!(
        parsed
            .deprecated_keys
            .contains(&"dream.max_model_calls".to_owned())
    );

    // Write a legacy v0.5.0 JSON-array session file.
    let legacy_line = serde_json::to_string(&json!([
        {"role":"user","content":"Legacy v0.5.0 prompt","_at":1_767_225_600_000u64},
        {"role":"assistant","content":"Legacy v0.5.0 reply"}
    ]))
    .unwrap();
    std::fs::write(
        sessions_dir.join("legacy-sess.jsonl"),
        format!("{legacy_line}\n"),
    )
    .unwrap();
    let store = Session::open(&sessions_dir, "legacy-sess").unwrap();
    let active = store.load_active_context().unwrap();
    assert_eq!(active.messages.len(), 2);
    assert_eq!(
        active.messages[0].message["content"],
        "Legacy v0.5.0 prompt"
    );
    drop(store);

    // Verify CLI commands succeed cleanly across all 4 languages without missing keys.
    for lang in ["en", "zh-CN", "zh-TW", "ja"] {
        // `status` may exit 2 when WeChat is not configured; ensure clean formatted output.
        let (_, st_out, st_err) = cli.run(&["status"], &[("NICO_LANG", lang)]);
        assert!(
            !st_out.is_empty() && st_err.is_empty(),
            "CLI `status` errored for lang={lang}: stdout={st_out} stderr={st_err}"
        );
        assert!(
            !st_out.contains("status.") && !st_out.contains("compact."),
            "untranslated i18n key leaked in lang={lang} `status`:\n{st_out}"
        );

        for sub in [
            &["config"][..],
            &["compact", "legacy-sess", "--status"][..],
            &["task", "status"][..],
        ] {
            let (ok, stdout, stderr) = cli.run(sub, &[("NICO_LANG", lang)]);
            assert!(
                ok,
                "CLI `{sub:?}` failed for lang={lang}: stdout={stdout} stderr={stderr}"
            );
            assert!(
                !stdout.contains("status.") && !stdout.contains("compact."),
                "untranslated i18n key leaked in lang={lang} `{sub:?}`:\n{stdout}"
            );
        }
        // `doctor` exits 0 or 2 (warnings for deprecated keys / unlinked channel), never crashes.
        let (_, doc_out, doc_err) = cli.run(&["doctor"], &[("NICO_LANG", lang)]);
        assert!(
            !doc_out.is_empty(),
            "doctor produced empty output for lang={lang}: {doc_err}"
        );
        assert!(
            doc_out.contains("dream.interval_secs") || doc_out.contains("deprecated"),
            "doctor should report legacy keys for lang={lang}: {doc_out}"
        );
    }
}
