// The lifecycle tests send SIGTERM/SIGINT and wait for exit; that is Unix-only.
#![cfg(unix)]
// Every spawned child is either waited on with try_wait or killed and waited.
#![allow(clippy::zombie_processes)]

mod support;

use serde_json::json;
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use support::{MockServer, Response};

fn write_private(path: &Path, body: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn setup(dir: &tempfile::TempDir, base_url: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let data = dir.path().join("data");
    let creds = data.join("nico-agents/credentials");
    let state = dir.path().join("state");
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(&creds).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&docs).unwrap();
    write_private(
        &creds.join("ilink.json"),
        &serde_json::to_vec(&json!({"bot_token":"token","baseurl":base_url,"ilink_bot_id":"bot","ilink_user_id":"owner"})).unwrap(),
    );
    write_private(
        &creds.join("ilink-state.json"),
        &serde_json::to_vec(&json!({"cursor":"","seen":[],"pending":null})).unwrap(),
    );
    write_private(&creds.join("deepseek.key"), b"test");
    let config = dir.path().join("config.toml");
    write_private(
        &config,
        format!(
            "provider = \"deepseek\"\nmodel = \"test-model\"\ntimeout_secs = 5\nhome = {:?}\ndocs = {:?}\ndeepseek_base = {:?}\n",
            state.to_string_lossy(),
            docs.to_string_lossy(),
            base_url
        )
        .as_bytes(),
    );
    (data, config)
}

fn spawn(data: &Path, config: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_nico-agents"))
        .arg("serve")
        .env("XDG_DATA_HOME", data)
        .env("NICO_CONFIG", config)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

async fn wait_for_poll(mock: &MockServer) {
    for _ in 0..200 {
        if mock.count("/ilink/bot/getupdates") >= 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("receiver never polled");
}

fn terminate(pid: u32, signal: &str) {
    let status = Command::new("kill")
        .args([signal, &pid.to_string()])
        .status()
        .unwrap();
    assert!(status.success());
}

async fn wait_exit(mut child: Child) -> Option<std::process::ExitStatus> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = child.kill();
    None
}

#[tokio::test]
async fn binary_exits_cleanly_on_sigterm_and_sigint() {
    for signal in ["-TERM", "-INT"] {
        let dir = tempfile::tempdir().unwrap();
        let mock = MockServer::start(|_| {
            Response::json(200, &json!({"ret":0,"msgs":[],"get_updates_buf":""}))
                .delayed(Duration::from_secs(30))
        })
        .await;
        let (data, config) = setup(&dir, &mock.url);
        let child = spawn(&data, &config);
        wait_for_poll(&mock).await;
        terminate(child.id(), signal);
        let status = wait_exit(child)
            .await
            .expect("service did not exit on signal");
        assert!(status.success(), "exit status for {signal}: {status:?}");
    }
}

#[tokio::test]
async fn second_receiver_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockServer::start(|_| {
        Response::json(200, &json!({"ret":0,"msgs":[],"get_updates_buf":""}))
            .delayed(Duration::from_secs(30))
    })
    .await;
    let (data, config) = setup(&dir, &mock.url);
    let first = spawn(&data, &config);
    wait_for_poll(&mock).await;
    let mut second = spawn(&data, &config);
    let started = Instant::now();
    let mut code = None;
    while started.elapsed() < Duration::from_secs(5) {
        if let Some(status) = second.try_wait().unwrap() {
            code = status.code();
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if code.is_none() {
        let _ = second.kill();
        let _ = second.wait();
    }
    terminate(first.id(), "-TERM");
    let status = wait_exit(first).await.expect("first receiver did not stop");
    assert!(status.success());
    assert_eq!(
        code,
        Some(17),
        "a duplicate start uses the dedicated exit code systemd never restarts"
    );
}
