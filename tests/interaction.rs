//! The receiver keeps serving messages while a Dreaming run is in progress.

mod support;

use nico_agents::{
    agent, dream,
    ilink::{self, Endpoint, run_loop},
    lifecycle,
    runtime::Activity,
    session,
};

fn seed_due_daily_state(home: &std::path::Path) {
    let state = lifecycle::DailyState {
        last_completed_day: Some("2020-01-01".to_owned()),
        ..Default::default()
    };
    lifecycle::save(home, &state).unwrap();
}
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use support::{Fixture, MockServer, Response, body};

fn message(id: u64, text: &str) -> Value {
    json!({
        "message_type": 1,
        "from_user_id": "owner",
        "message_id": id,
        "context_token": "ctx",
        "item_list": [{"type":1, "text_item": {"text": text}}]
    })
}

fn is_dream(request: &support::Request) -> bool {
    body(request)["messages"]
        .as_array()
        .and_then(|messages| messages.first())
        .and_then(|message| message["content"].as_str())
        .is_some_and(|system| system.contains("# Dreaming run"))
}

/// One inbound batch, delivered only once Dreaming is already running; the
/// Dreaming request is slow while the Awake reply is immediate.
async fn receiver_mock(batch: Value) -> (MockServer, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let polls = Arc::new(AtomicUsize::new(0));
    let dreams = Arc::new(AtomicUsize::new(0));
    let state = Arc::new(std::sync::Mutex::new(Some(batch)));
    let mock = {
        let polls = polls.clone();
        let dreams = dreams.clone();
        MockServer::start(
            move |request| match request.path.split('?').next().unwrap_or("") {
                "/ilink/bot/getupdates" => {
                    polls.fetch_add(1, Ordering::SeqCst);
                    let messages = if dreams.load(Ordering::SeqCst) == 0 {
                        // Nothing to deliver until the background run has begun.
                        None
                    } else {
                        state.lock().unwrap().take()
                    };
                    Response::json(
                        200,
                        &json!({
                            "ret": 0,
                            "msgs": messages.unwrap_or_else(|| json!([])),
                            "get_updates_buf": "cursor-1"
                        }),
                    )
                }
                "/ilink/bot/sendmessage" => Response::json(200, &json!({"ret": 0})),
                _ => {
                    if is_dream(request) {
                        dreams.fetch_add(1, Ordering::SeqCst);
                        let chunks = vec![
                            support::sse_data(&json!({"choices":[{"delta":{"content":"整理中"}}]})),
                            support::sse_data(
                                &json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
                            ),
                            "data: [DONE]\n\n".to_owned(),
                        ];
                        Response {
                            status: 200,
                            content_type: "text/event-stream".into(),
                            headers: Vec::new(),
                            chunks: chunks.into_iter().map(String::into_bytes).collect(),
                            delay_before: Duration::from_secs(5),
                            delay_between: Duration::ZERO,
                        }
                    } else {
                        support::sse_text("好的，我在")
                    }
                }
            },
        )
    }
    .await;
    (mock, polls, dreams)
}

#[tokio::test]
async fn user_messages_are_answered_while_dreaming_runs() {
    let fixture = Fixture::new();
    let (mock, polls, dreams) = receiver_mock(json!([message(1, "在吗")])).await;
    let settings = {
        let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
        settings.dream.idle_secs = 0;
        settings
    };
    agent::prepare(&settings).unwrap();
    seed_due_daily_state(&settings.home);
    let record = session::Session::open(&settings.sessions, "chat").unwrap();
    record
        .append(&[json!({"role":"user","content":"旧的经历"})])
        .unwrap();
    drop(record);

    std::fs::create_dir_all(fixture.path("ilink")).unwrap();
    let ep = Endpoint::new(&mock.url, "token", "owner", fixture.path("ilink")).unwrap();
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    let activity = Activity::new();
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let dreaming = tokio::spawn(dream::scheduler(
        settings.clone(),
        activity.clone(),
        stop_rx,
    ));
    let turn = {
        let settings = settings.clone();
        let activity = activity.clone();
        move |session: String, text: String| {
            let settings = settings.clone();
            let activity = activity.clone();
            async move {
                activity.poke();
                let _busy = activity.enter();
                agent::run_turn(&settings, &session, &text, false).await
            }
        }
    };
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
    let shutdown = async move {
        let _ = shutdown_rx.await;
    };
    let loop_task = tokio::spawn(async move {
        let started = Instant::now();
        let result = run_loop(
            &ep,
            &mut state,
            &turn,
            shutdown,
            Duration::from_millis(50),
            &mut (),
        )
        .await;
        (started.elapsed(), result)
    });

    // Wait for the reply, which must not wait for the slow Dreaming request.
    let mut waited = Duration::ZERO;
    while mock.count("/ilink/bot/sendmessage") == 0 && waited < Duration::from_secs(4) {
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += Duration::from_millis(20);
    }
    assert_eq!(
        mock.count("/ilink/bot/sendmessage"),
        1,
        "the reply was delayed by Dreaming"
    );
    assert!(waited < Duration::from_secs(3), "reply took {waited:?}");
    assert_eq!(
        dreams.load(Ordering::SeqCst),
        1,
        "the background run was not in flight"
    );
    let sent = mock
        .requests_to("/ilink/bot/sendmessage")
        .pop()
        .expect("one send");
    assert!(sent.body.contains("好的，我在"), "{}", sent.body);
    // Long polling kept running while Dreaming was active.
    assert!(
        polls.load(Ordering::SeqCst) >= 2,
        "polling stalled during Dreaming"
    );

    // The background run yielded instead of finishing under the user's feet.
    for _ in 0..100 {
        if dream::load(&settings.home).unwrap().last_status == "cancelled" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "cancelled", "{checkpoint:?}");
    assert!(
        checkpoint.positions.is_empty(),
        "a cancelled run must not advance"
    );

    let _ = shutdown_tx.send(());
    let (_, result) = loop_task.await.unwrap();
    result.unwrap();
    stop_tx.send(true).unwrap();
    dreaming.abort();
}

#[tokio::test]
async fn a_batch_of_messages_is_never_dropped_by_dreaming() {
    let fixture = Fixture::new();
    let (mock, _polls, _dreams) =
        receiver_mock(json!([message(1, "第一件事"), message(2, "第二件事"),])).await;
    let settings = {
        let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
        settings.dream.idle_secs = 0;
        settings
    };
    agent::prepare(&settings).unwrap();
    seed_due_daily_state(&settings.home);
    let record = session::Session::open(&settings.sessions, "chat").unwrap();
    record
        .append(&[json!({"role":"user","content":"旧的经历"})])
        .unwrap();
    drop(record);

    std::fs::create_dir_all(fixture.path("ilink")).unwrap();
    let ep = Endpoint::new(&mock.url, "token", "owner", fixture.path("ilink")).unwrap();
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    let activity = Activity::new();
    let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let dreaming = tokio::spawn(dream::scheduler(
        settings.clone(),
        activity.clone(),
        stop_rx,
    ));
    let turn = {
        let settings = settings.clone();
        let activity = activity.clone();
        move |session: String, text: String| {
            let settings = settings.clone();
            let activity = activity.clone();
            async move {
                activity.poke();
                let _busy = activity.enter();
                agent::run_turn(&settings, &session, &text, false).await
            }
        }
    };
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
    let shutdown = async move {
        let _ = shutdown_rx.await;
    };
    let loop_task = tokio::spawn(async move {
        run_loop(
            &ep,
            &mut state,
            &turn,
            shutdown,
            Duration::from_millis(50),
            &mut (),
        )
        .await
    });
    let mut waited = Duration::ZERO;
    while mock.count("/ilink/bot/sendmessage") < 2 && waited < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += Duration::from_millis(20);
    }
    assert_eq!(
        mock.count("/ilink/bot/sendmessage"),
        2,
        "a message was lost"
    );
    let saved = ilink::load_state(&fixture.path("ilink")).unwrap();
    assert_eq!(saved["seen"].as_array().unwrap().len(), 2);
    let _ = shutdown_tx.send(());
    loop_task.await.unwrap().unwrap();
    dreaming.abort();
}

#[tokio::test]
async fn dreaming_never_messages_the_user() {
    let fixture = Fixture::new();
    let sends = Arc::new(AtomicUsize::new(0));
    let dream_calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let sends = sends.clone();
        let dream_calls = dream_calls.clone();
        MockServer::start(
            move |request| match request.path.split('?').next().unwrap_or("") {
                "/ilink/bot/getupdates" => {
                    Response::json(200, &json!({"ret":0,"msgs":[],"get_updates_buf":"c"}))
                }
                "/ilink/bot/sendmessage" => {
                    sends.fetch_add(1, Ordering::SeqCst);
                    Response::json(200, &json!({"ret": 0}))
                }
                _ => {
                    dream_calls.fetch_add(1, Ordering::SeqCst);
                    support::sse_text("整理完成")
                }
            },
        )
    }
    .await;
    let settings = {
        let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
        settings.dream.idle_secs = 0;
        settings
    };
    agent::prepare(&settings).unwrap();
    seed_due_daily_state(&settings.home);
    let record = session::Session::open(&settings.sessions, "chat").unwrap();
    record
        .append(&[json!({"role":"user","content":"经历"})])
        .unwrap();
    drop(record);

    std::fs::create_dir_all(fixture.path("ilink")).unwrap();
    let ep = Endpoint::new(&mock.url, "token", "owner", fixture.path("ilink")).unwrap();
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    let activity = Activity::new();
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let dreaming = tokio::spawn(dream::scheduler(
        settings.clone(),
        activity.clone(),
        stop_rx,
    ));
    let turn = {
        let settings = settings.clone();
        move |session: String, text: String| {
            let settings = settings.clone();
            async move { agent::run_turn(&settings, &session, &text, false).await }
        }
    };
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
    let shutdown = async move {
        let _ = shutdown_rx.await;
    };
    let loop_task = tokio::spawn(async move {
        run_loop(
            &ep,
            &mut state,
            &turn,
            shutdown,
            Duration::from_millis(50),
            &mut (),
        )
        .await
    });
    let mut waited = Duration::ZERO;
    while dream_calls.load(Ordering::SeqCst) == 0 && waited < Duration::from_secs(3) {
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += Duration::from_millis(20);
    }
    assert!(
        dream_calls.load(Ordering::SeqCst) >= 1,
        "the background run never started"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        sends.load(Ordering::SeqCst),
        0,
        "Dreaming contacted the user"
    );
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "completed");
    let _ = shutdown_tx.send(());
    loop_task.await.unwrap().unwrap();
    stop_tx.send(true).unwrap();
    dreaming.abort();
}
