//! Acceptance: experience becomes memory, and memory is recalled in a later
//! Awake session — the loop the whole phase exists for.

mod support;

use nico_agents::{agent, dream, runtime::Activity, session};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use support::{Fixture, MockServer, sse_text, sse_tool, system_prompt};

fn is_dream(request: &support::Request) -> bool {
    system_prompt(request).contains("# Dreaming run")
}

#[tokio::test]
async fn dreaming_consolidates_experience_and_a_later_session_recalls_it() {
    let fixture = Fixture::new();
    let dream_calls = Arc::new(AtomicUsize::new(0));
    let awake_calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let dream_calls = dream_calls.clone();
        let awake_calls = awake_calls.clone();
        MockServer::start(move |request| {
            if is_dream(request) {
                match dream_calls.fetch_add(1, Ordering::SeqCst) {
                    0 => {
                        let write = json!({
                            "path": "memory/coffee.md",
                            "content": "# 咖啡\n\n用户只喝手冲咖啡，不加糖。（来自 2026-01-01 的对话）\n"
                        });
                        sse_tool("d1", "write", &write.to_string())
                    }
                    1 => {
                        let edit = json!({
                            "path": "MEMORY.md",
                            "edits": [{
                                "oldText": "## 知识导航",
                                "newText": "## 知识导航\n\n- memory/coffee.md — 用户的咖啡偏好"
                            }]
                        });
                        sse_tool("d2", "edit", &edit.to_string())
                    }
                    _ => sse_text("记录了咖啡偏好，并加进了导航"),
                }
            } else {
                match awake_calls.fetch_add(1, Ordering::SeqCst) {
                    0 => {
                        let system = system_prompt(request);
                        assert!(
                            system.contains("memory/coffee.md — 用户的咖啡偏好"),
                            "navigation line missing from the next session: {system}"
                        );
                        sse_tool("a1", "read", r#"{"path":"memory/coffee.md"}"#)
                    }
                    _ => {
                        let result = support::last_tool_result(request);
                        assert!(result.contains("用户只喝手冲咖啡"), "{result}");
                        sse_text("你只喝手冲，不加糖。")
                    }
                }
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    let record = session::Session::open(&settings.sessions, "wechat-owner").unwrap();
    record
        .append(&[
            json!({"role":"user","content":"我只喝手冲咖啡，不加糖","_at":1_767_225_600_000u64}),
            json!({"role":"assistant","content":"记住了"}),
        ])
        .unwrap();
    drop(record);

    let first = dream::run_once(
        &settings,
        &Activity::new(),
        dream::Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(first.status, dream::Status::Completed, "{}", first.reason);
    assert!(fixture.workspace_file("memory/coffee.md").is_file());
    assert!(
        std::fs::read_to_string(fixture.workspace_file("MEMORY.md"))
            .unwrap()
            .contains("memory/coffee.md — 用户的咖啡偏好")
    );

    // The consolidation is auditable: metadata, transcript and checkpoint agree.
    let dreams = dream::dreams_dir(&settings.home);
    let meta: Value = serde_json::from_slice(
        &std::fs::read(dreams.join(format!("{}.json", first.run_id))).unwrap(),
    )
    .unwrap();
    assert_eq!(meta["status"], "completed");
    assert_eq!(meta["tool_calls"], 2);
    assert!(dreams.join(format!("{}.jsonl", first.run_id)).is_file());
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "completed");
    assert_eq!(checkpoint.positions.len(), 1);

    // Running Dreaming again with no new experience does nothing at all.
    let before = dream_calls.load(Ordering::SeqCst);
    let again = dream::run_once(
        &settings,
        &Activity::new(),
        dream::Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(again.status, dream::Status::Skipped);
    assert!(again.run_id.is_empty());
    assert_eq!(dream_calls.load(Ordering::SeqCst), before);
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "skipped");
    assert_eq!(
        checkpoint.positions.len(),
        1,
        "a skip must not lose progress"
    );

    // A brand new session, hours later: the agent answers from its own memory.
    let reply = agent::run_turn(&settings, "later-session", "我平时喝什么？", false)
        .await
        .unwrap();
    assert_eq!(reply, "你只喝手冲，不加糖。");
    assert_eq!(dream_calls.load(Ordering::SeqCst), 3);
    assert_eq!(awake_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn remembered_documents_stay_editable_as_knowledge_grows() {
    // The agent reorganizes its own knowledge using write, bash (mv/rm), and edit.
    let fixture = Fixture::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let calls = calls.clone();
        MockServer::start(move |request| match calls.fetch_add(1, Ordering::SeqCst) {
            0 => {
                let write = json!({"path": "inbox/note.md", "content": "临时笔记：要整理成 projects/book.md"});
                sse_tool("c1", "write", &write.to_string())
            }
            1 => sse_tool(
                "c2",
                "bash",
                r#"{"command":"mkdir -p projects && mv inbox/note.md projects/book.md"}"#,
            ),
            2 => {
                assert!(
                    support::last_tool_result(request).contains("(no output)"),
                    "{}",
                    support::last_tool_result(request)
                );
                let edit = json!({
                    "path": "projects/book.md",
                    "edits": [{
                        "oldText": "临时笔记：",
                        "newText": "# 写书计划\n\n"
                    }]
                });
                sse_tool("c3", "edit", &edit.to_string())
            }
            _ => {
                assert!(
                    support::last_tool_result(request).contains("Edited projects/book.md"),
                    "{}",
                    support::last_tool_result(request)
                );
                sse_text("整理完成")
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    let reply = agent::run_turn(&settings, "organize", "把笔记整理一下", false)
        .await
        .unwrap();
    assert_eq!(reply, "整理完成");
    let plan = std::fs::read_to_string(fixture.workspace_file("projects/book.md")).unwrap();
    assert!(plan.starts_with("# 写书计划"), "{plan}");
    assert!(!fixture.workspace_file("inbox/note.md").exists());
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[tokio::test]
async fn moving_workspace_and_state_keeps_memory_history_and_progress() {
    // Backup/restore semantics: workspace + state + config is the whole agent.
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("记住了")).await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    agent::run_turn(&settings, "day-1", "我在写一本书", false)
        .await
        .unwrap();
    std::fs::write(
        fixture.workspace_file("MEMORY.md"),
        "关键记忆：用户在写一本书\n",
    )
    .unwrap();
    let first = dream::run_once(
        &settings,
        &Activity::new(),
        dream::Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(first.status, dream::Status::Completed);
    assert_eq!(dream::load(&settings.home).unwrap().positions.len(), 1);

    // Copy the workspace and the state directory to a "new host".
    let moved = fixture.path("moved");
    copy_dir(&settings.workspace, &moved.join("workspace"));
    copy_dir(&settings.home, &moved.join("state"));
    let mut migrated = settings.clone();
    migrated.workspace = moved.join("workspace");
    migrated.home = moved.join("state");
    migrated.sessions = moved.join("state/sessions");

    // Knowledge, history and the Dreaming checkpoint all survived.
    let checkpoint = dream::load(&migrated.home).unwrap();
    assert_eq!(checkpoint.last_status, "completed");
    assert_eq!(checkpoint.positions.len(), 1);
    let skipped = dream::run_once(
        &migrated,
        &Activity::new(),
        dream::Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        skipped.status,
        dream::Status::Skipped,
        "history was consolidated again after migration"
    );
    assert_eq!(
        session::list(&migrated.sessions).unwrap().len(),
        1,
        "history did not survive the copy"
    );

    mock.clear();
    let reply = agent::run_turn(&migrated, "day-2", "继续写", false)
        .await
        .unwrap();
    assert_eq!(reply, "记住了");
    let system = support::system_prompt(&mock.requests()[0]);
    assert!(system.contains("关键记忆：用户在写一本书"), "{system}");
    assert_eq!(session::list(&migrated.sessions).unwrap().len(), 2);
}
