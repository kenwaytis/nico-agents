mod support;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use nico_agents::openai::{Client, now_ms};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use support::{MockServer, Response, sse_data};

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

fn write_creds(dir: &Path, access: &str, refresh: &str, expires_at: u64) {
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    let value = json!({"access_token":access, "refresh_token":refresh, "expires_at":expires_at});
    nico_agents::auth::write_private(&dir, "openai.json", &serde_json::to_vec(&value).unwrap())
        .unwrap();
}

fn read_creds(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("openai.json")).unwrap()).unwrap()
}

fn refresh_success(access: &str, refresh: &str) -> Response {
    Response::json(
        200,
        &json!({"access_token":access, "refresh_token":refresh, "expires_in":3600}),
    )
}

fn codex_stream(text: &str) -> Response {
    Response::sse(&[
        &sse_data(&json!({"type":"response.output_text.delta","output_index":0,"delta":text})),
        &sse_data(
            &json!({"type":"response.completed","response":{"status":"completed","output":[]}}),
        ),
    ])
}

async fn setup(
    handler: impl Fn(&support::Request) -> Response + Send + Sync + 'static,
) -> MockServer {
    MockServer::start(handler).await
}

#[tokio::test]
async fn refreshes_expired_token_and_rotates_refresh_token() {
    let dir = tempfile::tempdir().unwrap();
    let expired = jwt("old", (now_ms() / 1000).saturating_sub(60));
    write_creds(dir.path(), &expired, "refresh-1", now_ms() - 60_000);
    let fresh = jwt("fresh", now_ms() / 1000 + 3600);
    let auth = setup({
        let fresh = fresh.clone();
        move |request| {
            assert!(request.body.contains("grant_type=refresh_token"));
            assert!(request.body.contains("refresh_token=refresh-1"));
            refresh_success(&fresh, "refresh-2")
        }
    })
    .await;
    let client = Client::new("http://unused", &auth.url, dir.path().to_path_buf(), 10).unwrap();
    let access = client.ensure_access(None).await.unwrap();
    assert_eq!(access.token, fresh);
    assert_eq!(access.account, "acct");
    assert_eq!(auth.count("/oauth/token"), 1);
    let stored = read_creds(dir.path());
    assert_eq!(stored["refresh_token"], "refresh-2");
    assert!(stored["expires_at"].as_u64().unwrap() > now_ms());
    assert!(stored["refresh_in_flight"].is_null());
}

#[tokio::test]
async fn valid_token_needs_no_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let valid = jwt("valid", now_ms() / 1000 + 3600);
    write_creds(dir.path(), &valid, "refresh-1", now_ms() + 3_600_000);
    let auth = setup(|_| refresh_success("unused", "unused")).await;
    let client = Client::new("http://unused", &auth.url, dir.path().to_path_buf(), 10).unwrap();
    assert_eq!(client.ensure_access(None).await.unwrap().token, valid);
    assert_eq!(auth.count("/oauth/token"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_refreshes_happen_once() {
    let dir = tempfile::tempdir().unwrap();
    let expired = jwt("old", (now_ms() / 1000).saturating_sub(60));
    write_creds(dir.path(), &expired, "refresh-1", now_ms() - 60_000);
    let fresh = jwt("fresh", now_ms() / 1000 + 3600);
    let auth = setup({
        let fresh = fresh.clone();
        move |_| {
            Response::json(
                200,
                &json!({"access_token":fresh, "refresh_token":"refresh-2", "expires_in":3600}),
            )
            .delayed(Duration::from_millis(200))
        }
    })
    .await;
    let dir = dir.path().to_path_buf();
    let url = auth.url.clone();
    let a = tokio::spawn({
        let dir = dir.clone();
        let url = url.clone();
        let fresh = fresh.clone();
        async move {
            let client = Client::new("http://unused", &url, dir, 10).unwrap();
            let access = client.ensure_access(None).await.unwrap();
            assert_eq!(access.token, fresh);
        }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let b = tokio::spawn({
        let dir = dir.clone();
        let url = url.clone();
        let fresh = fresh.clone();
        async move {
            let client = Client::new("http://unused", &url, dir, 10).unwrap();
            let access = client.ensure_access(None).await.unwrap();
            assert_eq!(access.token, fresh);
        }
    });
    a.await.unwrap();
    b.await.unwrap();
    assert_eq!(
        auth.count("/oauth/token"),
        1,
        "second caller must reuse the rotated credential"
    );
}

#[tokio::test]
async fn already_refreshed_by_another_caller_is_reused() {
    let dir = tempfile::tempdir().unwrap();
    let valid = jwt("valid", now_ms() / 1000 + 3600);
    write_creds(dir.path(), &valid, "refresh-1", now_ms() + 3_600_000);
    let auth = setup(|_| refresh_success("unused", "unused")).await;
    let client = Client::new("http://unused", &auth.url, dir.path().to_path_buf(), 10).unwrap();
    let access = client.ensure_access(Some("stale-token")).await.unwrap();
    assert_eq!(access.token, valid);
    assert_eq!(auth.count("/oauth/token"), 0);
}

#[tokio::test]
async fn failed_refresh_keeps_original_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let expired = jwt("old", (now_ms() / 1000).saturating_sub(60));
    write_creds(dir.path(), &expired, "refresh-1", now_ms() - 60_000);
    let auth = setup(|_| Response::json(401, &json!({"error":"invalid_grant"}))).await;
    let client = Client::new("http://unused", &auth.url, dir.path().to_path_buf(), 10).unwrap();
    assert!(client.ensure_access(None).await.is_err());
    let stored = read_creds(dir.path());
    assert_eq!(stored["access_token"], expired);
    assert_eq!(stored["refresh_token"], "refresh-1");
    assert_eq!(stored["reauth_required"], true);
    assert_eq!(auth.count("/oauth/token"), 1);
}

#[tokio::test]
async fn uncertain_refresh_is_not_retried_with_rotating_token() {
    let dir = tempfile::tempdir().unwrap();
    let expired = jwt("old", (now_ms() / 1000).saturating_sub(60));
    write_creds(dir.path(), &expired, "refresh-1", now_ms() - 60_000);
    // A closed port: the refresh request fails without a definitive answer.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let client = Client::new(
        "http://unused",
        &format!("http://{addr}"),
        dir.path().to_path_buf(),
        2,
    )
    .unwrap();
    let error = client.ensure_access(None).await.err().unwrap().to_string();
    assert!(error.contains("uncertain"));
    let stored = read_creds(dir.path());
    assert_eq!(stored["refresh_in_flight"], true);
    assert_eq!(stored["refresh_token"], "refresh-1");
    let second = client.ensure_access(None).await.err().unwrap().to_string();
    assert!(second.contains("uncertain"));
}

#[tokio::test]
async fn unauthorized_response_triggers_one_refresh_and_retry() {
    let dir = tempfile::tempdir().unwrap();
    let old = jwt("old", now_ms() / 1000 + 3600);
    let fresh = jwt("fresh", now_ms() / 1000 + 3600);
    write_creds(dir.path(), &old, "refresh-1", now_ms() + 3_600_000);
    let auth = setup({
        let fresh = fresh.clone();
        move |_| refresh_success(&fresh, "refresh-2")
    })
    .await;
    let codex = setup({
        let old = old.clone();
        let fresh = fresh.clone();
        move |request| {
            let authorization = request
                .headers
                .get("authorization")
                .cloned()
                .unwrap_or_default();
            if authorization == format!("Bearer {old}") {
                Response::json(401, &json!({"error":{"code":"token_expired"}}))
            } else {
                assert_eq!(authorization, format!("Bearer {fresh}"));
                codex_stream("hi")
            }
        }
    })
    .await;
    let client = Client::new(&codex.url, &auth.url, dir.path().to_path_buf(), 10).unwrap();
    let reply = client
        .complete("gpt-test", "low", "system", &[], false)
        .await
        .unwrap();
    assert_eq!(reply["content"], "hi");
    assert_eq!(auth.count("/oauth/token"), 1);
    assert_eq!(codex.count("/codex/responses"), 2);
}

#[tokio::test]
async fn repeated_unauthorized_asks_for_login() {
    let dir = tempfile::tempdir().unwrap();
    let old = jwt("old", now_ms() / 1000 + 3600);
    let fresh = jwt("fresh", now_ms() / 1000 + 3600);
    write_creds(dir.path(), &old, "refresh-1", now_ms() + 3_600_000);
    let auth = setup(move |_| refresh_success(&fresh, "refresh-2")).await;
    let codex = setup(|_| Response::json(401, &json!({"error":{"code":"token_expired"}}))).await;
    let client = Client::new(&codex.url, &auth.url, dir.path().to_path_buf(), 10).unwrap();
    let error = client
        .complete("gpt-test", "low", "system", &[], false)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("auth openai"), "{error}");
    assert_eq!(auth.count("/oauth/token"), 1);
    assert_eq!(codex.count("/codex/responses"), 2, "only one retry");
}

#[tokio::test]
async fn refresh_lock_is_released_after_use() {
    let dir = tempfile::tempdir().unwrap();
    let expired = jwt("old", (now_ms() / 1000).saturating_sub(60));
    write_creds(dir.path(), &expired, "refresh-1", now_ms() - 60_000);
    let fresh = jwt("fresh", now_ms() / 1000 + 3600);
    let auth = setup({
        let fresh = fresh.clone();
        move |_| refresh_success(&fresh, "refresh-2")
    })
    .await;
    let client = Client::new("http://unused", &auth.url, dir.path().to_path_buf(), 10).unwrap();
    client.ensure_access(None).await.unwrap();
    // A subsequent call re-reads the file under a released lock and needs no refresh.
    assert_eq!(client.ensure_access(None).await.unwrap().token, fresh);
    assert_eq!(auth.count("/oauth/token"), 1);
}
