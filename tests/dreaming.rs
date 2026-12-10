//! Dreaming lifecycle: incremental consolidation, checkpoints, budgets,
//! cancellation and scheduling, exercised against a scripted provider.

mod support;

use nico_agents::{
    agent,
    dream::{self, Status, Trigger},
    runtime::Activity,
    session,
};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use support::{Fixture, MockServer, Response, body, sse_text, sse_tool};

/// Adds one finished conversation turn to a session record.
fn add_turn(settings: &agent::Settings, name: &str, text: &str) {
    let record = session::Session::open(&settings.sessions, name).unwrap();
    record
        .append(&[json!({"role":"user","content":text,"_at":1_767_225_600_000u64})])
        .unwrap();
}

fn dream_prompt(request: &support::Request) -> String {
    body(request)["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .and_then(|message| message["content"].as_str())
        .unwrap_or("")
        .to_owned()
}

fn tool_names(request: &support::Request) -> Vec<String> {
    body(request)["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .map(|tool| tool["function"]["name"].as_str().unwrap_or("").to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn run_consolidates_new_experience_and_advances_the_checkpoint() {
    let fixture = Fixture::new();
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        MockServer::start(move |request| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                let write = json!({
                    "path": "memory/preferences.md",
                    "content": "# 偏好\n\n- 用户喜欢手冲咖啡\n"
                });
                assert!(dream_prompt(request).contains("我最近只喝手冲咖啡"));
                assert!(tool_names(request).contains(&"edit".to_owned()));
                sse_tool("c1", "write", &write.to_string())
            } else {
                sse_text("记录了咖啡偏好")
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "wechat-owner", "我最近只喝手冲咖啡");

    let activity = Activity::new();
    let report = dream::run_once(
        &settings,
        &activity,
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed, "{}", report.reason);
    assert_eq!(report.turns, 1);
    assert_eq!(report.sessions, 1);
    assert_eq!(report.model_calls, 2);
    assert_eq!(report.tool_calls, 1);
    assert!(report.summary.contains("咖啡"));
    assert!(fixture.workspace_file("memory/preferences.md").is_file());

    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "completed");
    assert!(checkpoint.last_success_ms > 0);
    assert_eq!(checkpoint.positions["wechat-owner.jsonl"].turns, 1);
    assert_eq!(
        checkpoint.positions["wechat-owner.jsonl"].bytes,
        report_bytes(&settings, "wechat-owner")
    );

    // The run leaves an auditable transcript and metadata record.
    let dreams = dream::dreams_dir(&settings.home);
    let transcript =
        std::fs::read_to_string(dreams.join(format!("{}.jsonl", report.run_id))).unwrap();
    assert!(transcript.contains("memory/preferences.md"));
    let meta: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dreams.join(format!("{}.json", report.run_id))).unwrap(),
    )
    .unwrap();
    assert_eq!(meta["status"], "completed");
    assert_eq!(meta["sessions"], 1);
    assert_eq!(meta["turns"], 1);
    assert_eq!(meta["trigger"], "manual");
    assert!(
        meta["advanced_positions"]["wechat-owner.jsonl"]["bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(requests.load(Ordering::SeqCst), 2);
}

fn report_bytes(settings: &agent::Settings, name: &str) -> u64 {
    std::fs::metadata(settings.sessions.join(format!("{name}.jsonl")))
        .unwrap()
        .len()
}

#[tokio::test]
async fn nothing_new_is_skipped_without_a_model_call() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("不该被调用")).await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();

    let activity = Activity::new();
    let report = dream::run_once(
        &settings,
        &activity,
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Skipped);
    assert!(
        mock.requests().is_empty(),
        "skipping must not call the model"
    );
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "skipped");
    assert!(checkpoint.last_attempt_ms > 0);
    assert!(checkpoint.positions.is_empty());
}

#[tokio::test]
async fn only_new_records_are_sent_to_the_next_run() {
    let fixture = Fixture::new();
    let first = MockServer::start(|_| sse_text("第一次整理")).await;
    let settings = fixture.settings(&first.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "chat", "第一句内容");
    let activity = Activity::new();
    let report = dream::run_once(
        &settings,
        &activity,
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed);

    add_turn(&settings, "chat", "第二句内容");
    let second = MockServer::start(|request| {
        let prompt = dream_prompt(request);
        assert!(prompt.contains("第二句内容"), "{prompt}");
        assert!(
            !prompt.contains("第一句内容"),
            "old experience was replayed: {prompt}"
        );
        sse_text("第二次整理")
    })
    .await;
    let mut settings = settings;
    settings.deepseek_base = second.url.clone();
    let report = dream::run_once(
        &settings,
        &activity,
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed);
    assert_eq!(report.turns, 1, "only the new turn should be consolidated");
    assert_eq!(second.requests().len(), 1);
}

#[tokio::test]
async fn failure_does_not_advance_the_checkpoint_and_retry_works() {
    let fixture = Fixture::new();
    let failing = MockServer::start(|_| Response::json(400, &json!({"error":"bad request"}))).await;
    let settings = fixture.settings(&failing.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "chat", "重要经历");
    let activity = Activity::new();
    let report = dream::run_once(
        &settings,
        &activity,
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Failed);
    assert!(report.reason.contains("400"), "{}", report.reason);
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "failed");
    assert!(
        checkpoint.positions.is_empty(),
        "a failed run must not advance"
    );
    assert!(checkpoint.last_success_ms == 0);
    let dreams = dream::dreams_dir(&settings.home);
    let meta: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dreams.join(format!("{}.json", report.run_id))).unwrap(),
    )
    .unwrap();
    assert_eq!(meta["status"], "failed");

    // A later run re-processes the same experience and succeeds. The prompt warns
    // that documents may already be partially updated.
    let healthy = MockServer::start(|request| {
        let prompt = dream_prompt(request);
        assert!(prompt.contains("重要经历"));
        assert!(
            prompt.contains("上一次整理没有正常结束（failed）"),
            "{prompt}"
        );
        sse_text("补上了")
    })
    .await;
    let mut settings = settings;
    settings.deepseek_base = healthy.url.clone();
    let report = dream::run_once(
        &settings,
        &activity,
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed);
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.positions["chat.jsonl"].turns, 1);
}

#[tokio::test]
async fn user_activity_cancels_a_running_dream() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("slow").delayed(Duration::from_secs(30))).await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "chat", "经历");
    let activity = Activity::new();
    let report = tokio::time::timeout(Duration::from_secs(5), async {
        let run = dream::run_once(
            &settings,
            &activity,
            Trigger::Manual { force: false },
            false,
        );
        let poke = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            activity.poke();
        };
        tokio::join!(run, poke).0.unwrap()
    })
    .await
    .expect("cancellation must be prompt");
    assert_eq!(report.status, Status::Cancelled, "{}", report.reason);
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "cancelled");
    assert!(checkpoint.positions.is_empty());
}

#[tokio::test]
async fn dreaming_exceeds_old_model_and_tool_call_caps_and_completes() {
    // v0.6.0: artificial model_calls/tool_calls/wall-clock caps are removed;
    // Dreaming continues until consolidation is complete.
    let fixture = Fixture::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let calls = calls.clone();
        MockServer::start(move |_| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            if n < 20 {
                let path = if n.is_multiple_of(2) {
                    "MEMORY.md"
                } else {
                    "USER.md"
                };
                sse_tool(&format!("c{n}"), "read", &format!(r#"{{"path":"{path}"}}"#))
            } else {
                sse_text("完成超过旧预算的多步整理")
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "chat", "重要经历");
    let report = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed, "{}", report.reason);
    assert_eq!(report.model_calls, 21);
    assert_eq!(report.tool_calls, 20);
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.positions["chat.jsonl"].turns, 1);
}

#[tokio::test]
async fn concurrent_runs_are_rejected() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("slow").delayed(Duration::from_millis(600))).await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "chat", "经历");
    let activity = Activity::new();
    let first = {
        let settings = settings.clone();
        let activity = activity.clone();
        tokio::spawn(async move {
            dream::run_once(
                &settings,
                &activity,
                Trigger::Manual { force: false },
                false,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    let second = dream::run_once(
        &settings,
        &activity,
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(second.status, Status::Skipped);
    assert!(
        second.reason.contains("already in progress"),
        "{}",
        second.reason
    );
    let first = first.await.unwrap().unwrap();
    assert_eq!(first.status, Status::Completed);
}

#[tokio::test]
async fn dreaming_gets_strictly_the_four_general_purpose_tools() {
    let fixture = Fixture::new();
    let seen = Arc::new(std::sync::Mutex::new(None));
    let mock = {
        let seen = seen.clone();
        MockServer::start(move |request| {
            *seen.lock().unwrap() = Some(tool_names(request));
            sse_text("完成")
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "chat", "经历");
    let report = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed);
    let names = seen.lock().unwrap().clone().unwrap();
    assert_eq!(names, vec!["bash", "read", "write", "edit"]);
    assert!(
        !names
            .iter()
            .any(|name| name.contains("send") || name.contains("message"))
    );
}

#[tokio::test]
async fn scheduler_consolidates_when_daily_rotation_due_and_stops_on_shutdown() {
    let fixture = Fixture::new();
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        MockServer::start(move |_| {
            requests.fetch_add(1, Ordering::SeqCst);
            sse_text("后台整理完成")
        })
    }
    .await;
    let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
    settings.dream.idle_secs = 0;
    settings.dream.schedule = "04:00".into();
    settings.dream.timezone = "UTC".into();
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "chat", "经历");
    // Seed daily-state so yesterday was completed and today's 04:00 rotation is due now.
    let daily = nico_agents::lifecycle::DailyState {
        active_logical_day: Some("2020-01-01".into()),
        last_completed_day: Some("2020-01-01".into()),
        ..nico_agents::lifecycle::DailyState::default()
    };
    nico_agents::lifecycle::save(&settings.home, &daily).unwrap();
    let activity = Activity::new();
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(dream::scheduler(
        settings.clone(),
        activity.clone(),
        stop_rx,
    ));
    for _ in 0..200 {
        if requests.load(Ordering::SeqCst) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "the scheduler never consolidated"
    );
    stop_tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("scheduler did not stop")
        .unwrap();
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "completed");
}

#[tokio::test]
async fn scheduler_skips_dreaming_when_disabled_but_rotates_sessions() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("never")).await;
    let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
    settings.dream.enabled = false;
    settings.dream.idle_secs = 0;
    settings.dream.schedule = "04:00".into();
    settings.dream.timezone = "UTC".into();
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "chat", "经历");
    let mut daily = nico_agents::lifecycle::DailyState {
        active_logical_day: Some("2020-01-01".into()),
        last_completed_day: Some("2020-01-01".into()),
        ..nico_agents::lifecycle::DailyState::default()
    };
    daily.active_sessions.insert("chat".into(), "chat".into());
    nico_agents::lifecycle::save(&settings.home, &daily).unwrap();
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(dream::scheduler(settings.clone(), Activity::new(), stop_rx));
    for _ in 0..100 {
        let st = nico_agents::lifecycle::load(&settings.home).unwrap();
        if st.last_completed_day.as_deref() != Some("2020-01-01") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop_tx.send(true).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    assert!(
        mock.requests().is_empty(),
        "Dreaming must not call model when disabled"
    );
    let cp = dream::load(&settings.home).unwrap();
    assert!(
        cp.positions.is_empty(),
        "unprocessed experience must not be falsely marked consolidated when Dreaming is disabled"
    );
}

#[tokio::test]
async fn scheduler_waits_while_the_agent_is_busy() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("不该运行")).await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    let mut settings = settings;
    settings.dream.idle_secs = 0;
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "chat", "经历");
    let activity = Activity::new();
    let busy = activity.enter();
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(dream::scheduler(settings, activity.clone(), stop_rx));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        mock.requests().is_empty(),
        "dreaming ran while the agent was busy"
    );
    drop(busy);
    stop_tx.send(true).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
}

#[tokio::test]
async fn a_large_experience_backlog_is_drained_across_multiple_pages_in_one_run() {
    // v0.6.0: experience_page_bytes is a page size, not a total Dreaming budget.
    // All unprocessed records are consolidated across pages in one continuous run.
    let fixture = Fixture::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let calls = calls.clone();
        MockServer::start(move |_request| {
            calls.fetch_add(1, Ordering::SeqCst);
            sse_text("整理本页完成")
        })
    }
    .await;
    let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
    settings.dream.experience_page_bytes = 32 * 1024;
    agent::prepare(&settings).unwrap();
    let record = session::Session::open(&settings.sessions, "chat").unwrap();
    let long = "长".repeat(600);
    for index in 0..120 {
        record
            .append(&[json!({
                "role": "user",
                "content": format!("第{index}段经历：{long}"),
                "_at": 1_767_225_600_000u64 + index * 1000
            })])
            .unwrap();
    }
    drop(record);
    let report = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed, "{}", report.reason);
    assert!(
        report.pages >= 3,
        "expected multi-page draining, got {}",
        report.pages
    );
    assert_eq!(report.turns, 120, "all 120 turns should be consolidated");
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.positions["chat.jsonl"].turns, 120);
    assert_eq!(
        checkpoint.positions["chat.jsonl"].bytes,
        report_bytes(&settings, "chat")
    );
}

#[tokio::test]
async fn an_interrupted_run_is_detected_and_retried() {
    // A crash between "run started" and "checkpoint saved" must be visible to the
    // next run, so the model knows documents may already be partially updated.
    let fixture = Fixture::new();
    let slow = MockServer::start(|_| sse_text("late").delayed(Duration::from_secs(30))).await;
    let settings = fixture.settings(&slow.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    add_turn(&settings, "chat", "重要经历");
    let activity = Activity::new();
    let task = {
        let settings = settings.clone();
        let activity = activity.clone();
        tokio::spawn(async move {
            dream::run_once(
                &settings,
                &activity,
                Trigger::Manual { force: false },
                false,
            )
            .await
        })
    };
    let mut running = false;
    for _ in 0..300 {
        if dream::load(&settings.home).unwrap().last_status == "running" {
            running = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(running, "the run never recorded that it started");
    // Simulate a crash: the task is dropped without its final checkpoint save.
    task.abort();
    let _ = task.await;
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "running");
    assert!(checkpoint.positions.is_empty());

    let healthy = MockServer::start(|request| {
        let prompt = dream_prompt(request);
        assert!(prompt.contains("没有正常结束（running）"), "{prompt}");
        sse_text("补上了")
    })
    .await;
    let mut settings = settings;
    settings.deepseek_base = healthy.url.clone();
    let report = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed, "{}", report.reason);
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "completed");
    assert_eq!(checkpoint.positions["chat.jsonl"].turns, 1);
}
