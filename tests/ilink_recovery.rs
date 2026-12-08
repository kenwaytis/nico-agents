mod support;

use anyhow::Result;
use nico_agents::ilink::{
    Endpoint, load_state, poll_once, process_pending, quarantine_discard_in, quarantine_list_in,
    quarantine_retry_in, quarantine_show_in, save_state,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use support::{MockServer, Response};

fn endpoint(url: &str, secret: &Path) -> Endpoint {
    Endpoint::new(url, "token", "owner", secret.to_path_buf()).unwrap()
}

fn message(id: u64, text: &str) -> Value {
    json!({
        "message_type": 1,
        "from_user_id": "owner",
        "message_id": id,
        "context_token": "ctx",
        "item_list": [{"type":1, "text_item": {"text": text}}]
    })
}

fn pending(phase: &str, id: &str, reply: Option<&str>) -> Value {
    let mut value = json!({"id":id,"user":"owner","context":"ctx","text":"hello","session":"wechat-test","phase":phase});
    if let Some(reply) = reply {
        value["reply"] = json!(reply);
    }
    value
}

fn state_with(value: Value) -> Value {
    json!({"cursor":"","seen":[],"pending":value})
}

fn count_calls(
    turn_calls: &Arc<AtomicUsize>,
) -> impl Fn(String, String) -> std::future::Ready<Result<String>> {
    let calls = turn_calls.clone();
    move |_session: String, _text: String| {
        calls.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Ok("reply".to_owned()))
    }
}

#[tokio::test]
async fn received_restart_processes_and_sends() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|_| Response::json(200, &json!({"ret":0}))).await;
    let mut state = state_with(pending("received", "1", None));
    let calls = Arc::new(AtomicUsize::new(0));
    process_pending(
        &endpoint(&mock.url, dir.path()),
        &mut state,
        &count_calls(&calls),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let sends = mock.requests_to("/ilink/bot/sendmessage");
    assert_eq!(sends.len(), 1);
    assert!(sends[0].body.contains("reply"));
    assert_eq!(state["pending"]["phase"], "sent");
    assert_eq!(load_state(dir.path()).unwrap()["pending"]["phase"], "sent");
}

#[tokio::test]
async fn ready_to_send_restart_sends_without_model() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|_| Response::json(200, &json!({"ret":0}))).await;
    let mut state = state_with(pending("ready_to_send", "2", Some("prepared")));
    let calls = Arc::new(AtomicUsize::new(0));
    process_pending(
        &endpoint(&mock.url, dir.path()),
        &mut state,
        &count_calls(&calls),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let sends = mock.requests_to("/ilink/bot/sendmessage");
    assert_eq!(sends.len(), 1);
    assert!(sends[0].body.contains("prepared"));
    assert_eq!(state["pending"]["phase"], "sent");
}

#[tokio::test]
async fn sent_restart_does_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|_| Response::json(500, &json!({}))).await;
    let mut state = state_with(pending("sent", "3", Some("done")));
    let calls = Arc::new(AtomicUsize::new(0));
    process_pending(
        &endpoint(&mock.url, dir.path()),
        &mut state,
        &count_calls(&calls),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(mock.requests().is_empty());
    assert_eq!(state["pending"]["phase"], "sent");
}

#[tokio::test]
async fn sending_unknown_is_quarantined_without_resend() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|_| Response::json(200, &json!({"ret":0}))).await;
    let mut state = state_with(pending("sending_unknown", "4", Some("maybe sent")));
    let calls = Arc::new(AtomicUsize::new(0));
    process_pending(
        &endpoint(&mock.url, dir.path()),
        &mut state,
        &count_calls(&calls),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(
        mock.requests().is_empty(),
        "unknown sends must not be retried"
    );
    assert!(state["pending"].is_null());
    let files: Vec<_> = std::fs::read_dir(dir.path().join("quarantine"))
        .unwrap()
        .collect();
    assert_eq!(files.len(), 1);
}

#[tokio::test]
async fn processing_is_quarantined_not_reexecuted() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|_| Response::json(200, &json!({"ret":0}))).await;
    let mut state = state_with(pending("processing", "5", None));
    let calls = Arc::new(AtomicUsize::new(0));
    process_pending(
        &endpoint(&mock.url, dir.path()),
        &mut state,
        &count_calls(&calls),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(mock.requests().is_empty());
    assert!(state["pending"].is_null());
}

#[tokio::test]
async fn duplicate_messages_execute_once() {
    let dir = tempfile::tempdir().unwrap();
    let polls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let polls = polls.clone();
        MockServer::start(move |request| {
            if request.path.starts_with("/ilink/bot/getupdates") {
                polls.fetch_add(1, Ordering::SeqCst);
                Response::json(
                    200,
                    &json!({
                        "ret":0,
                        "msgs":[message(10, "hello"), message(10, "hello")],
                        "get_updates_buf":"batch-1"
                    }),
                )
            } else {
                Response::json(200, &json!({"ret":0}))
            }
        })
        .await
    };
    let mut state = state_with(Value::Null);
    let calls = Arc::new(AtomicUsize::new(0));
    let turn = count_calls(&calls);
    let ep = endpoint(&mock.url, dir.path());
    poll_once(&ep, &mut state, &turn).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(mock.count("/ilink/bot/sendmessage"), 1);
    assert_eq!(state["cursor"], "batch-1");
    // Redelivery of the same batch (e.g. crash before cursor persistence).
    poll_once(&ep, &mut state, &turn).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(mock.count("/ilink/bot/sendmessage"), 1);
}

#[tokio::test]
async fn batch_messages_survive_lost_cursor_save() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(move |request| {
        if request.path.starts_with("/ilink/bot/getupdates") {
            Response::json(
                200,
                &json!({
                    "ret":0,
                    "msgs":[message(20, "one"), message(21, "two")],
                    "get_updates_buf":"batch-2"
                }),
            )
        } else {
            Response::json(200, &json!({"ret":0}))
        }
    })
    .await;
    let mut state = state_with(Value::Null);
    let calls = Arc::new(AtomicUsize::new(0));
    let turn = count_calls(&calls);
    let ep = endpoint(&mock.url, dir.path());
    poll_once(&ep, &mut state, &turn).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(mock.count("/ilink/bot/sendmessage"), 2);
    assert_eq!(state["cursor"], "batch-2");
    // Simulate a crash before the cursor was persisted: both messages reappear.
    state["cursor"] = json!("");
    poll_once(&ep, &mut state, &turn).await.unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "seen list prevents re-execution"
    );
    assert_eq!(mock.count("/ilink/bot/sendmessage"), 2);
    assert_eq!(state["cursor"], "batch-2");
}

#[tokio::test]
async fn quarantined_message_does_not_block_later_messages() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(move |request| {
        if request.path.starts_with("/ilink/bot/getupdates") {
            Response::json(
                200,
                &json!({
                    "ret":0,
                    "msgs":[message(30, "bad"), message(31, "good")],
                    "get_updates_buf":"batch-3"
                }),
            )
        } else {
            Response::json(200, &json!({"ret":0}))
        }
    })
    .await;
    let mut state = state_with(Value::Null);
    let calls = Arc::new(AtomicUsize::new(0));
    let turn = {
        let calls = calls.clone();
        move |_session: String, text: String| {
            calls.fetch_add(1, Ordering::SeqCst);
            async move {
                if text == "bad" {
                    Err(anyhow::anyhow!("model failed"))
                } else {
                    Ok("good reply".to_owned())
                }
            }
        }
    };
    poll_once(&endpoint(&mock.url, dir.path()), &mut state, &turn)
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let sends = mock.requests_to("/ilink/bot/sendmessage");
    assert_eq!(sends.len(), 1);
    assert!(sends[0].body.contains("good reply"));
    assert_eq!(state["pending"]["phase"], "sent");
    assert_eq!(state["cursor"], "batch-3");
    let files: Vec<_> = std::fs::read_dir(dir.path().join("quarantine"))
        .unwrap()
        .collect();
    assert_eq!(files.len(), 1);
}

fn write_quarantine(secret: &Path, id: &str, phase: &str, reply: Option<&str>) -> String {
    let name = format!("{:x}", Sha256::digest(id.as_bytes()));
    let dir = secret.join("quarantine");
    std::fs::create_dir_all(&dir).unwrap();
    let mut message = pending(phase, id, reply);
    message["id"] = json!(id);
    let record = json!({"received_at": 1, "message": message});
    std::fs::write(dir.join(format!("{name}.json")), record.to_string()).unwrap();
    name
}

#[tokio::test]
async fn quarantine_retry_is_safe_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let name = write_quarantine(dir.path(), "40", "processing", None);
    assert!(quarantine_retry_in(dir.path(), &name, false).is_err());
    let state = load_state(dir.path()).unwrap();
    assert!(state["pending"].is_null());
    quarantine_retry_in(dir.path(), &name, true).unwrap();
    let state = load_state(dir.path()).unwrap();
    assert_eq!(state["pending"]["phase"], "received");

    save_state(dir.path(), &state_with(Value::Null)).unwrap();
    let name = write_quarantine(dir.path(), "41", "ready_to_send", Some("prepared"));
    quarantine_retry_in(dir.path(), &name, false).unwrap();
    let state = load_state(dir.path()).unwrap();
    assert_eq!(state["pending"]["phase"], "ready_to_send");
}

#[tokio::test]
async fn quarantine_records_can_be_listed_and_shown() {
    let dir = tempfile::tempdir().unwrap();
    let name = write_quarantine(dir.path(), "45", "sending_unknown", Some("maybe"));
    quarantine_list_in(dir.path()).unwrap();
    quarantine_show_in(dir.path(), &name).unwrap();
    assert!(quarantine_show_in(dir.path(), "not-hex").is_err());
    assert!(quarantine_show_in(dir.path(), &"0".repeat(64)).is_err());
}

#[tokio::test]
async fn quarantine_records_can_be_discarded() {
    let dir = tempfile::tempdir().unwrap();
    let name = write_quarantine(dir.path(), "42", "processing", None);
    quarantine_discard_in(dir.path(), &name).unwrap();
    assert!(
        !dir.path()
            .join("quarantine")
            .join(format!("{name}.json"))
            .exists()
    );
    assert!(quarantine_discard_in(dir.path(), &name).is_err());
}

#[tokio::test]
async fn retry_refuses_to_overwrite_pending_work() {
    let dir = tempfile::tempdir().unwrap();
    let name = write_quarantine(dir.path(), "43", "ready_to_send", Some("prepared"));
    let state = state_with(pending("received", "44", None));
    save_state(dir.path(), &state).unwrap();
    assert!(quarantine_retry_in(dir.path(), &name, false).is_err());
}
