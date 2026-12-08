mod support;

use nico_agents::ilink::{Endpoint, load_state, process_pending, run_loop};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use support::{MockServer, Response};
use tokio::sync::{Mutex, oneshot};

fn message(id: u64, text: &str) -> Value {
    json!({
        "message_type": 1,
        "from_user_id": "owner",
        "message_id": id,
        "context_token": "ctx",
        "item_list": [{"type":1, "text_item": {"text": text}}]
    })
}

fn endpoint(url: &str, secret: &Path) -> Endpoint {
    Endpoint::new(url, "token", "owner", secret.to_path_buf()).unwrap()
}

use std::path::Path;

async fn wait_for(mock: &MockServer, path: &str, count: usize) {
    for _ in 0..200 {
        if mock.count(path) >= count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {path}");
}

#[tokio::test]
async fn shutdown_during_long_poll_is_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|_| {
        Response::json(200, &json!({"ret":0})).delayed(Duration::from_secs(30))
    })
    .await;
    let ep = endpoint(&mock.url, dir.path());
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    let (tx, rx) = oneshot::channel();
    let shutdown = async move {
        let _ = rx.await;
    };
    let turn = |_: String, _: String| async { Ok::<String, anyhow::Error>("x".into()) };
    let handle = tokio::spawn(async move {
        let started = Instant::now();
        let result = run_loop(
            &ep,
            &mut state,
            &turn,
            shutdown,
            Duration::from_millis(10),
            &mut (),
        )
        .await;
        (started.elapsed(), result)
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    tx.send(()).unwrap();
    let (elapsed, result) = handle.await.unwrap();
    result.unwrap();
    assert!(
        elapsed < Duration::from_secs(2),
        "slow shutdown: {elapsed:?}"
    );
}

#[tokio::test]
async fn shutdown_during_backoff_is_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|_| Response::json(503, &json!({"ret":-1}))).await;
    let ep = endpoint(&mock.url, dir.path());
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    let (tx, rx) = oneshot::channel();
    let shutdown = async move {
        let _ = rx.await;
    };
    let turn = |_: String, _: String| async { Ok::<String, anyhow::Error>("x".into()) };
    let handle = tokio::spawn(async move {
        let started = Instant::now();
        let result = run_loop(
            &ep,
            &mut state,
            &turn,
            shutdown,
            Duration::from_secs(30),
            &mut (),
        )
        .await;
        (started.elapsed(), result)
    });
    wait_for(&mock, "/ilink/bot/getupdates", 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    tx.send(()).unwrap();
    let (elapsed, result) = handle.await.unwrap();
    result.unwrap();
    assert!(
        elapsed < Duration::from_secs(2),
        "slow shutdown: {elapsed:?}"
    );
}

#[tokio::test]
async fn shutdown_during_model_call_keeps_processing_state() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|request| {
        if request.path.starts_with("/ilink/bot/getupdates") {
            Response::json(
                200,
                &json!({"ret":0,"msgs":[message(1, "hello")],"get_updates_buf":"b"}),
            )
        } else {
            Response::json(200, &json!({"ret":0}))
        }
    })
    .await;
    let ep = endpoint(&mock.url, dir.path());
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    let (started_tx, started_rx) = oneshot::channel();
    let (stop_tx, stop_rx) = oneshot::channel();
    let started_tx = Arc::new(Mutex::new(Some(started_tx)));
    let turn = {
        let started_tx = started_tx.clone();
        move |_: String, _: String| {
            let started_tx = started_tx.clone();
            async move {
                if let Some(tx) = started_tx.lock().await.take() {
                    let _ = tx.send(());
                }
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok::<String, anyhow::Error>("late".into())
            }
        }
    };
    let shutdown = async move {
        let _ = stop_rx.await;
    };
    let handle = tokio::spawn(async move {
        let started = Instant::now();
        let result = run_loop(
            &ep,
            &mut state,
            &turn,
            shutdown,
            Duration::from_millis(10),
            &mut (),
        )
        .await;
        (started.elapsed(), result)
    });
    started_rx.await.unwrap();
    stop_tx.send(()).unwrap();
    let (elapsed, result) = handle.await.unwrap();
    result.unwrap();
    assert!(
        elapsed < Duration::from_secs(2),
        "slow shutdown: {elapsed:?}"
    );
    let saved = load_state(dir.path()).unwrap();
    assert_eq!(saved["pending"]["phase"], "processing");
    assert_eq!(mock.count("/ilink/bot/sendmessage"), 0);
}

#[tokio::test]
async fn shutdown_during_send_keeps_unknown_state() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|request| {
        if request.path.starts_with("/ilink/bot/getupdates") {
            Response::json(
                200,
                &json!({"ret":0,"msgs":[message(2, "hello")],"get_updates_buf":"b"}),
            )
        } else {
            Response::json(200, &json!({"ret":0})).delayed(Duration::from_secs(30))
        }
    })
    .await;
    let ep = endpoint(&mock.url, dir.path());
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    let (stop_tx, stop_rx) = oneshot::channel();
    let shutdown = async move {
        let _ = stop_rx.await;
    };
    let turn = |_: String, _: String| async { Ok::<String, anyhow::Error>("reply".into()) };
    let handle = tokio::spawn(async move {
        let started = Instant::now();
        let result = run_loop(
            &ep,
            &mut state,
            &turn,
            shutdown,
            Duration::from_millis(10),
            &mut (),
        )
        .await;
        (started.elapsed(), result)
    });
    wait_for(&mock, "/ilink/bot/sendmessage", 1).await;
    stop_tx.send(()).unwrap();
    let (elapsed, result) = handle.await.unwrap();
    result.unwrap();
    assert!(
        elapsed < Duration::from_secs(2),
        "slow shutdown: {elapsed:?}"
    );
    let saved = load_state(dir.path()).unwrap();
    assert_eq!(saved["pending"]["phase"], "sending_unknown");
    // A restart must quarantine, never resend, an attempt with unknown outcome.
    let fast = MockServer::start(|_| Response::json(200, &json!({"ret":0}))).await;
    let mut saved = saved;
    process_pending(
        &endpoint(&fast.url, dir.path()),
        &mut saved,
        &|_: String, _: String| async { Ok::<String, anyhow::Error>("x".into()) },
    )
    .await
    .unwrap();
    assert!(fast.requests().is_empty());
    assert!(saved["pending"].is_null());
}

#[tokio::test]
async fn transient_poll_failure_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let polls = Arc::new(AtomicUsize::new(0));
    let (stop_tx, stop_rx) = oneshot::channel();
    let stop_tx = Arc::new(Mutex::new(Some(stop_tx)));
    let mock = {
        let polls = polls.clone();
        let stop_tx = stop_tx.clone();
        MockServer::start(move |request| {
            if request.path.starts_with("/ilink/bot/getupdates") {
                let n = polls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    Response::json(503, &json!({"ret":-1}))
                } else {
                    Response::json(
                        200,
                        &json!({"ret":0,"msgs":[message(3, "hello")],"get_updates_buf":"b"}),
                    )
                }
            } else {
                if let Some(tx) = stop_tx.try_lock().ok().and_then(|mut t| t.take()) {
                    let _ = tx.send(());
                }
                Response::json(200, &json!({"ret":0}))
            }
        })
    }
    .await;
    let ep = endpoint(&mock.url, dir.path());
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    let shutdown = async move {
        let _ = stop_rx.await;
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let turn = {
        let calls = calls.clone();
        move |_: String, _: String| {
            calls.fetch_add(1, Ordering::SeqCst);
            async { Ok::<String, anyhow::Error>("reply".into()) }
        }
    };
    run_loop(
        &ep,
        &mut state,
        &turn,
        shutdown,
        Duration::from_millis(10),
        &mut (),
    )
    .await
    .unwrap();
    assert!(polls.load(Ordering::SeqCst) >= 2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(mock.count("/ilink/bot/sendmessage"), 1);
}

#[tokio::test]
async fn model_failure_does_not_stop_service() {
    let dir = tempfile::tempdir().unwrap();
    let polls = Arc::new(AtomicUsize::new(0));
    let (stop_tx, stop_rx) = oneshot::channel();
    let stop_tx = Arc::new(Mutex::new(Some(stop_tx)));
    let mock = {
        let polls = polls.clone();
        let stop_tx = stop_tx.clone();
        MockServer::start(move |request| {
            if request.path.starts_with("/ilink/bot/getupdates") {
                let n = polls.fetch_add(1, Ordering::SeqCst);
                let value = match n {
                    0 => json!({"ret":0,"msgs":[message(4, "bad")],"get_updates_buf":"b1"}),
                    1 => json!({"ret":0,"msgs":[message(5, "good")],"get_updates_buf":"b2"}),
                    _ => {
                        if let Some(tx) = stop_tx.try_lock().ok().and_then(|mut t| t.take()) {
                            let _ = tx.send(());
                        }
                        json!({"ret":0,"msgs":[],"get_updates_buf":"b2"})
                    }
                };
                Response::json(200, &value)
            } else {
                Response::json(200, &json!({"ret":0}))
            }
        })
    }
    .await;
    let ep = endpoint(&mock.url, dir.path());
    let mut state = json!({"cursor":"","seen":[],"pending":null});
    let shutdown = async move {
        let _ = stop_rx.await;
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let turn = {
        let calls = calls.clone();
        move |_: String, _: String| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    Err(anyhow::anyhow!("model down"))
                } else {
                    Ok("recovered".to_owned())
                }
            }
        }
    };
    run_loop(
        &ep,
        &mut state,
        &turn,
        shutdown,
        Duration::from_millis(10),
        &mut (),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(mock.count("/ilink/bot/sendmessage"), 1);
    let saved = load_state(dir.path()).unwrap();
    assert_eq!(saved["pending"]["phase"], "sent");
}
