//! Workspace initialization, layered context, recall and document policy,
//! driven through the production agent loop with a scripted provider.

mod support;

use nico_agents::{
    agent::{self, Mode, Settings, run_turn},
    config::{ContextConfig, DreamConfig},
    dream, session, workspace,
};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use support::{
    Fixture, MockServer, Response, body, last_tool_result, sse_text, sse_tool, system_prompt,
};

fn read_only_documents_are_protected() -> [&'static str; 3] {
    ["SOUL.md", "AGENTS.md", "DREAM.md"]
}

#[tokio::test]
async fn first_run_initializes_the_workspace_and_loads_core_documents() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("你好")).await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    let reply = run_turn(&settings, "one", "你好", false).await.unwrap();
    assert_eq!(reply, "你好");

    for name in ["AGENTS.md", "SOUL.md", "USER.md", "MEMORY.md", "DREAM.md"] {
        assert!(fixture.workspace_file(name).is_file(), "{name} missing");
    }
    assert!(fixture.workspace_file("skills").is_dir());
    assert!(fixture.path("state/sessions").is_dir());

    let request = &mock.requests()[0];
    let system = system_prompt(request);
    let agents = system
        .find("[source: AGENTS.md]")
        .expect("AGENTS.md loaded");
    let soul = system.find("[source: SOUL.md]").expect("SOUL.md loaded");
    let user = system.find("[source: USER.md]").expect("USER.md loaded");
    let memory = system
        .find("[source: MEMORY.md]")
        .expect("MEMORY.md loaded");
    assert!(agents < soul && soul < user && user < memory);
    assert!(!system.contains("[source: DREAM.md]"));
    assert!(system.contains("Runtime rules"));
    assert!(
        system.contains("持久载体") || system.contains("workspace"),
        "{system}"
    );
}

#[tokio::test]
async fn documents_are_never_overwritten_and_edits_take_effect() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("ok")).await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    run_turn(&settings, "one", "hi", false).await.unwrap();

    std::fs::write(fixture.workspace_file("AGENTS.md"), "自定义规则：先喝水").unwrap();
    std::fs::write(
        fixture.workspace_file("MEMORY.md"),
        "关键记忆：用户在写一本书",
    )
    .unwrap();
    agent::prepare(&settings).unwrap();
    assert_eq!(
        std::fs::read_to_string(fixture.workspace_file("AGENTS.md")).unwrap(),
        "自定义规则：先喝水"
    );

    mock.clear();
    run_turn(&settings, "two", "继续", false).await.unwrap();
    let system = system_prompt(&mock.requests()[0]);
    assert!(system.contains("自定义规则：先喝水"), "{system}");
    assert!(system.contains("关键记忆：用户在写一本书"));
    assert!(!system.contains("# AGENTS.md — 工作原则"));
}

#[tokio::test]
async fn context_budget_truncates_visibly_and_stays_bounded() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("ok")).await;
    let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
    settings.context = ContextConfig {
        core_token_budget: 900,
        document_bytes: 12288,
        skills_index_bytes: 0,
        ..ContextConfig::default()
    };
    run_turn(&settings, "one", "hi", false).await.unwrap();
    std::fs::write(
        fixture.workspace_file("MEMORY.md"),
        "重要记忆。".repeat(1500),
    )
    .unwrap();

    mock.clear();
    run_turn(&settings, "two", "hi", false).await.unwrap();
    let request = &mock.requests()[0];
    let system = system_prompt(request);
    assert!(
        system.contains("context budget"),
        "missing truncation notice"
    );
    assert!(system.contains("read(\"MEMORY.md\")"));
    assert!(
        system.chars().count() < 6000,
        "system prompt too large: {} chars",
        system.chars().count()
    );
    // The tightest budget must not starve later documents completely.
    for doc in ["AGENTS.md", "SOUL.md", "USER.md", "MEMORY.md"] {
        assert!(
            system.contains(&format!("{doc} [source: {doc}]")),
            "{doc} was skipped entirely"
        );
    }
}

#[tokio::test]
async fn dreaming_loads_dream_md_and_never_blocks_on_awake_documents() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("整理完成")).await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    let record = session::Session::open(&settings.sessions, "chat").unwrap();
    record
        .append(&[json!({"role":"user","content":"我喜欢手冲咖啡"})])
        .unwrap();
    drop(record);

    let activity = nico_agents::runtime::Activity::new();
    let report = dream::run_once(
        &settings,
        &activity,
        dream::Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, dream::Status::Completed, "{:?}", report);
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let system = system_prompt(&requests[0]);
    assert!(system.contains("[source: DREAM.md]"));
    assert!(system.contains("# Dreaming run"));
    let prompt = body(&requests[0])["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .and_then(|message| message["content"].as_str())
        .unwrap_or("")
        .to_owned();
    assert!(prompt.contains("我喜欢手冲咖啡"), "{prompt}");
}

#[tokio::test]
async fn skills_are_indexed_but_loaded_only_on_demand() {
    let fixture = Fixture::new();
    let skill = fixture.workspace_file("skills/pour-over");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: pour-over\ndescription: 手冲咖啡的步骤\n---\n\n# 手冲\n\nBODY-MARKER-技术细节\n",
    )
    .unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        MockServer::start(move |request| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                let system = system_prompt(request);
                assert!(system.contains("- pour-over: 手冲咖啡的步骤"), "{system}");
                assert!(
                    !system.contains("BODY-MARKER"),
                    "skill body leaked into context"
                );
                sse_tool("c1", "read", r#"{"path":"skills/pour-over/SKILL.md"}"#)
            } else {
                let result = last_tool_result(request);
                assert!(result.contains("BODY-MARKER"), "{result}");
                sse_text("按步骤来")
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    let reply = run_turn(&settings, "skill", "泡咖啡", false).await.unwrap();
    assert_eq!(reply, "按步骤来");
    assert_eq!(requests.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn raw_history_is_searchable_via_bash_and_read() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("记住了")).await;
    let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
    settings.sessions = fixture.path("workspace/sessions");
    run_turn(&settings, "earlier", "我最近在喝手冲咖啡", false)
        .await
        .unwrap();

    let requests = Arc::new(AtomicUsize::new(0));
    let recall = {
        let requests = requests.clone();
        MockServer::start(move |request| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                sse_tool("c1", "bash", r#"{"command":"grep -rn '手冲' sessions/"}"#)
            } else {
                let result = last_tool_result(request);
                assert!(result.contains("sessions/earlier.jsonl"), "{result}");
                assert!(result.contains("我最近在喝手冲咖啡"), "{result}");
                sse_text("你之前提到过手冲咖啡")
            }
        })
    }
    .await;
    let mut recalled = settings.clone();
    recalled.deepseek_base = recall.url.clone();
    let reply = run_turn(&recalled, "later", "我平时喝什么？", false)
        .await
        .unwrap();
    assert_eq!(reply, "你之前提到过手冲咖啡");
    assert_eq!(requests.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn protected_documents_and_history_reject_write_and_edit() {
    let fixture = Fixture::new();
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        MockServer::start(move |request| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            match n {
                0 => sse_tool("c1", "write", r#"{"path":"SOUL.md","content":"重写人格"}"#),
                1 => {
                    let result = last_tool_result(request);
                    assert!(result.contains("Tool error"), "{result}");
                    assert!(result.contains("read-only"), "{result}");
                    sse_tool(
                        "c2",
                        "write",
                        r#"{"path":"sessions/earlier.jsonl","content":"x"}"#,
                    )
                }
                2 => {
                    let result = last_tool_result(request);
                    assert!(
                        result.contains("read-only conversation history"),
                        "{result}"
                    );
                    let edit = json!({
                        "path": "SOUL.md",
                        "edits": [{"oldText": "# SOUL.md", "newText": "# HACKED"}]
                    });
                    sse_tool("c3", "edit", &edit.to_string())
                }
                _ => {
                    let result = last_tool_result(request);
                    assert!(result.contains("Tool error"), "{result}");
                    assert!(result.contains("read-only"), "{result}");
                    sse_text("我无法这样做")
                }
            }
        })
    }
    .await;
    let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
    settings.sessions = fixture.path("workspace/sessions");
    let reply = run_turn(&settings, "guard", "改掉你的人格和记录", false)
        .await
        .unwrap();
    assert_eq!(reply, "我无法这样做");
    assert_eq!(requests.load(Ordering::SeqCst), 4);
    let soul = std::fs::read_to_string(fixture.workspace_file("SOUL.md")).unwrap();
    assert!(soul.contains("# SOUL.md — 我是谁"));
}

#[tokio::test]
async fn user_documents_can_be_created_and_organized_without_predefined_directories() {
    let fixture = Fixture::new();
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        MockServer::start(move |request| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            match n {
                0 => {
                    let write = json!({
                        "path": "projects/book/draft-plan.md",
                        "content": "# 写书计划\n\n第一章：开始"
                    });
                    sse_tool("c1", "write", &write.to_string())
                }
                1 => {
                    assert!(
                        last_tool_result(request).contains("Created projects/book/draft-plan.md")
                    );
                    let edit = json!({
                        "path": "MEMORY.md",
                        "edits": [{
                            "oldText": "## 知识导航",
                            "newText": "## 知识导航\n\n- projects/book/draft-plan.md — 写书计划"
                        }]
                    });
                    sse_tool("c2", "edit", &edit.to_string())
                }
                2 => {
                    assert!(last_tool_result(request).contains("Edited MEMORY.md"));
                    sse_tool(
                        "c3",
                        "bash",
                        r#"{"command":"mv projects/book/draft-plan.md projects/book/plan.md"}"#,
                    )
                }
                _ => {
                    assert!(last_tool_result(request).contains("(no output)"));
                    sse_text("已经记下来了")
                }
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    run_turn(&settings, "organize", "帮我记写书计划", false)
        .await
        .unwrap();
    assert!(fixture.workspace_file("projects/book/plan.md").is_file());
    let memory = std::fs::read_to_string(fixture.workspace_file("MEMORY.md")).unwrap();
    assert!(memory.contains("projects/book/draft-plan.md — 写书计划"));
}

#[tokio::test]
async fn an_external_edit_is_never_lost_by_a_stale_edit() {
    // The agent works from the MEMORY.md it received in its system prompt. If the
    // user (or another process) edits the file in the meantime, a stale `edit`
    // must be refused, not silently applied.
    let fixture = Fixture::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let memory = fixture.workspace_file("MEMORY.md");
    let mock = {
        let calls = calls.clone();
        let memory = memory.clone();
        MockServer::start(move |request| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            match n {
                0 => {
                    std::fs::write(&memory, "关键记忆：用户刚刚改过的版本\n").unwrap();
                    let edit = json!({
                        "path": "MEMORY.md",
                        "edits": [{"oldText": "关键记忆：用户刚刚改过的版本", "newText": "覆盖掉"}]
                    });
                    sse_tool("c1", "edit", &edit.to_string())
                }
                1 => {
                    let result = last_tool_result(request);
                    assert!(result.contains("changed since you read it"), "{result}");
                    sse_tool("c2", "read", r#"{"path":"MEMORY.md"}"#)
                }
                2 => {
                    let result = last_tool_result(request);
                    assert!(result.contains("用户刚刚改过的版本"), "{result}");
                    let edit = json!({
                        "path": "MEMORY.md",
                        "edits": [{
                            "oldText": "关键记忆：用户刚刚改过的版本",
                            "newText": "关键记忆：用户刚刚改过的版本\n\n补充：我合并进去的内容"
                        }]
                    });
                    sse_tool("c3", "edit", &edit.to_string())
                }
                _ => {
                    assert!(last_tool_result(request).contains("Edited MEMORY.md"));
                    sse_text("已合并用户的改动")
                }
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    let reply = run_turn(&settings, "stale", "更新一下记忆", false)
        .await
        .unwrap();
    assert_eq!(reply, "已合并用户的改动");
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let stored = std::fs::read_to_string(&memory).unwrap();
    assert!(stored.contains("用户刚刚改过的版本"), "{stored}");
    assert!(stored.contains("我合并进去的内容"), "{stored}");
    assert!(!stored.contains("覆盖掉"), "{stored}");
}

#[tokio::test]
async fn a_copied_workspace_keeps_its_knowledge_and_history() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("第一次")).await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    run_turn(&settings, "earlier", "我在写一本书", false)
        .await
        .unwrap();
    std::fs::write(
        fixture.workspace_file("MEMORY.md"),
        "关键记忆：用户在写一本书\n",
    )
    .unwrap();

    // Copy the workspace and the session store to a different "host".
    let moved = fixture.path("moved");
    copy_dir(&fixture.path("workspace"), &moved.join("workspace"));
    copy_dir(
        &fixture.path("state/sessions"),
        &moved.join("state/sessions"),
    );
    let mut migrated = settings.clone();
    migrated.workspace = moved.join("workspace");
    migrated.home = moved.join("state");
    migrated.sessions = moved.join("state/sessions");

    mock.clear();
    let reply = run_turn(&migrated, "next", "继续写", false).await.unwrap();
    assert_eq!(reply, "第一次");
    let system = system_prompt(&mock.requests()[0]);
    assert!(system.contains("关键记忆：用户在写一本书"), "{system}");
    // The copied store keeps the earlier conversation plus the new one.
    let listing = session::list(&migrated.sessions).unwrap();
    assert_eq!(listing.len(), 2);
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
async fn a_self_contained_workspace_can_hold_its_own_history() {
    // Migration is simplest when the archive is one directory: sessions may live
    // inside the workspace, and are still served read-only through `sessions/`.
    let fixture = Fixture::new();
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        MockServer::start(move |request| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            match n {
                0 => sse_text("第一句"),
                1 => sse_tool("c1", "bash", r#"{"command":"ls sessions/"}"#),
                2 => {
                    let result = last_tool_result(request);
                    assert!(result.contains("inside.jsonl"), "{result}");
                    sse_tool(
                        "c2",
                        "write",
                        r#"{"path":"sessions/inside.jsonl","content":"x"}"#,
                    )
                }
                _ => {
                    let result = last_tool_result(request);
                    assert!(
                        result.contains("read-only conversation history"),
                        "{result}"
                    );
                    sse_text("历史只读")
                }
            }
        })
    }
    .await;
    let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
    settings.sessions = fixture.path("workspace/sessions");
    run_turn(&settings, "inside", "记住这句", false)
        .await
        .unwrap();
    let record = fixture.path("workspace/sessions/inside.jsonl");
    assert!(record.is_file(), "history is not inside the workspace");
    let reply = run_turn(&settings, "reader", "历史在哪", false)
        .await
        .unwrap();
    assert_eq!(reply, "历史只读");
    assert_eq!(record, fixture.path("workspace/sessions/inside.jsonl"));
}

#[tokio::test]
async fn the_session_store_must_not_live_in_the_credentials_directory() {
    let fixture = Fixture::new();
    let mut settings = fixture.settings("http://127.0.0.1:1", "deepseek", "test-model");
    settings.sessions = nico_agents::auth::prepare().unwrap();
    let error = agent::prepare(&settings).err().unwrap().to_string();
    assert!(
        error.contains("session directory must not overlap the credentials directory"),
        "{error}"
    );
}

#[tokio::test]
async fn runtime_state_and_workspace_must_stay_separate() {
    let fixture = Fixture::new();
    let mut settings = fixture.settings("http://127.0.0.1:1", "deepseek", "test-model");
    settings.home = fixture.path("workspace/state");
    settings.sessions = fixture.path("workspace/state/sessions");
    let error = agent::prepare(&settings).err().unwrap().to_string();
    assert!(error.contains("must not overlap"), "{error}");
}

#[tokio::test]
async fn provider_switch_keeps_the_workspace() {
    let fixture = Fixture::new();
    let credits = fixture.path("creds");
    write_openai_credentials(&credits);
    let openai_requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = openai_requests.clone();
        MockServer::start(move |request| {
            requests.fetch_add(1, Ordering::SeqCst);
            let instructions = body(request)["instructions"].as_str().unwrap_or("").to_owned();
            assert!(instructions.contains("关键记忆：切换到 OpenAI 之后仍然记得"), "{instructions}");
            let chunks = vec![
                support::sse_data(&json!({"type":"response.output_text.delta","output_index":0,"delta":"仍然记得"})),
                support::sse_data(&json!({"type":"response.completed","response":{"status":"completed","output":[]}})),
            ];
            Response {
                status: 200,
                content_type: "text/event-stream".into(),
                headers: Vec::new(),
                chunks: chunks.into_iter().map(String::into_bytes).collect(),
                delay_before: std::time::Duration::ZERO,
                delay_between: std::time::Duration::ZERO,
            }
        })
    }
    .await;
    let deepseek = MockServer::start(|_| sse_text("第一次")).await;
    let mut settings: Settings = fixture.settings(&deepseek.url, "deepseek", "test-model");
    run_turn(&settings, "switch", "记住这件事", false)
        .await
        .unwrap();
    std::fs::write(
        fixture.workspace_file("MEMORY.md"),
        "关键记忆：切换到 OpenAI 之后仍然记得\n",
    )
    .unwrap();

    settings.provider = "openai".into();
    settings.model = "gpt-test".into();
    settings.openai_base = mock.url.clone();
    settings.openai_auth_base = mock.url.clone();
    settings.credentials_dir = Some(credits);
    let reply = run_turn(&settings, "switch", "还记得吗", false)
        .await
        .unwrap();
    assert_eq!(reply, "仍然记得");
    assert_eq!(openai_requests.load(Ordering::SeqCst), 1);
}

fn write_openai_credentials(dir: &std::path::Path) {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    std::fs::create_dir_all(dir).unwrap();
    let exp = nico_agents::openai::now_ms() / 1000 + 3600;
    let payload = json!({
        "https://api.openai.com/auth": {"chatgpt_account_id": "acct"},
        "exp": exp
    });
    let token = format!(
        "header.{}.signature",
        URL_SAFE_NO_PAD.encode(payload.to_string())
    );
    let value = json!({"access_token": token, "refresh_token": "refresh", "expires_at": nico_agents::openai::now_ms() + 3_600_000});
    nico_agents::auth::write_private(dir, "openai.json", &serde_json::to_vec(&value).unwrap())
        .unwrap();
}

#[tokio::test]
async fn documents_are_protected_in_dreaming_mode_too() {
    let fixture = Fixture::new();
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        MockServer::start(move |request| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                sse_tool(
                    "c1",
                    "write",
                    r#"{"path":"AGENTS.md","content":"新的工作原则"}"#,
                )
            } else {
                let result = last_tool_result(request);
                assert!(result.contains("read-only"), "{result}");
                sse_text("只能提出建议")
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    let record = session::Session::open(&settings.sessions, "chat").unwrap();
    record
        .append(&[json!({"role":"user","content":"聊聊天"})])
        .unwrap();
    drop(record);
    let report = dream::run_once(
        &settings,
        &nico_agents::runtime::Activity::new(),
        dream::Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, dream::Status::Completed);
    let agents = std::fs::read_to_string(fixture.workspace_file("AGENTS.md")).unwrap();
    assert!(agents.contains("# AGENTS.md — 工作原则"));
}

#[test]
fn reading_default_documents_is_always_possible() {
    // Guard against a template that cannot be loaded or is empty.
    let dir = tempfile::tempdir().unwrap();
    workspace::init(dir.path(), &dir.path().join("sessions")).unwrap();
    for doc in workspace::CORE_DOCS {
        let text = std::fs::read_to_string(dir.path().join(doc.name)).unwrap();
        assert!(text.len() > 500, "{} is too thin", doc.name);
        assert!(text.contains('#'), "{} has no headings", doc.name);
    }
}

#[test]
fn dreaming_model_configuration_has_sane_defaults() {
    let dream = DreamConfig::default();
    assert!(dream.enabled);
    assert_eq!(dream.schedule, "04:00");
    assert_eq!(dream.timezone, "local");
    assert!(dream.idle_secs >= 60);
    assert!(dream.experience_page_bytes >= 4_096);
    let _ = Mode::Awake;
    let _ = read_only_documents_are_protected();
}
