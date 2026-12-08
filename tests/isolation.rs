#![cfg(unix)]

use nico_agents::{auth, session::Session};
use std::os::unix::fs::PermissionsExt;

fn mode(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn session_data_is_private() {
    let dir = tempfile::tempdir().unwrap();
    let store = Session::open(dir.path(), "private").unwrap();
    store
        .append(&[serde_json::json!({"role":"user","content":"secret"})])
        .unwrap();
    store
        .tool_event(&serde_json::json!({"state":"started"}))
        .unwrap();
    assert_eq!(mode(&dir.path().join("sessions")), 0o700);
    assert_eq!(mode(&dir.path().join("sessions/private.jsonl")), 0o600);
    assert_eq!(
        mode(&dir.path().join("sessions/private.tools.jsonl")),
        0o600
    );
}

#[test]
fn private_file_writes_are_restricted() {
    let dir = tempfile::tempdir().unwrap();
    auth::write_private(dir.path(), "openai.json", b"{}").unwrap();
    assert_eq!(mode(&dir.path().join("openai.json")), 0o600);
}

#[test]
fn document_root_cannot_be_the_credential_directory() {
    let credentials = auth::prepare().unwrap();
    assert!(auth::ensure_separate(&credentials).is_err());
    let docs = tempfile::tempdir().unwrap();
    assert!(auth::ensure_separate(docs.path()).is_ok());
}
