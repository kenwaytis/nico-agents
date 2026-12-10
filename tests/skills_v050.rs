//! Comprehensive v0.5.0 Skills & Procedural Learning test suite:
//! - Agent Skills specification compatibility & validation
//! - Discovery, multi-source ownership, deterministic conflicts, progressive disclosure
//! - Explicit `/skill` activation & context-trimming recovery
//! - CLI (`nico skills ...`, `nico doctor`, 4-language i18n)
//! - End-to-end Awake <-> Dreaming procedural learning closed loop
//! - Security guardrails, Dreaming boundaries, and v0.4.x upgrade migration

mod support;

use nico_agents::{
    agent::{self, run_channel_turn, run_turn},
    config::ContextConfig,
    dream::{self, Status, Trigger},
    runtime::Activity,
    session, skills,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use support::{Fixture, MockServer, body, last_tool_result, sse_text, sse_tool, system_prompt};

fn write_skill(root: &Path, name: &str, content: &str) {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), content).unwrap();
}

fn standard_skill(name: &str, desc: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: {desc}\n---\n\n{body}\n")
}

struct CliHarness {
    dir: tempfile::TempDir,
}

impl CliHarness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let h = Self { dir };
        fs::create_dir_all(h.path("home")).unwrap();
        fs::create_dir_all(h.path("config/nico-agents")).unwrap();
        fs::create_dir_all(h.path("data")).unwrap();
        fs::create_dir_all(h.path("state")).unwrap();
        h.write_config("");
        h
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn write_config(&self, extra: &str) {
        let cfg = format!(
            "provider = \"deepseek\"\nmodel = \"test-model\"\ntimeout_secs = 5\nhome = {:?}\nworkspace = {:?}\n{extra}\n",
            self.path("state").to_string_lossy(),
            self.path("workspace").to_string_lossy(),
        );
        fs::write(self.path("config/nico-agents/config.toml"), cfg).unwrap();
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_nico-agents"))
            .args(args)
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env_remove("NICO_CONFIG")
            .env_remove("NICO_LANG")
            .env_remove("NICO_SKILLS_EXTRA_DIRS")
            .env_remove("DEEPSEEK_API_KEY")
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }
}

// ===========================================================================
// 1. Standard Compatibility & Validation
// ===========================================================================

#[test]
fn spec_validation_covers_optional_multiline_unknown_and_malformed_cases() {
    // Multiline folded description, metadata, allowed-tools, unknown field, non-English body.
    let rich = "\
---
name: log-triage
description: >
  Inspect journald logs and extract recurring service
  failures across restarts.
license: Apache-2.0
compatibility: Linux with systemd-journald
metadata:
  author: nico
  version: \"2.1\"
  origin: dreaming
allowed-tools: Bash(journalctl:*) Read
x-future-spec-field: keep-me
---

# 日志排查流程

1. 先检查最近 100 行日志。
";
    let parsed = skills::parse_and_validate(rich, Some("log-triage"));
    assert!(parsed.is_valid(), "{:?}", parsed.issues);
    let meta = parsed.metadata.unwrap();
    assert_eq!(meta.name, "log-triage");
    assert!(meta.description.contains("Inspect journald logs"));
    assert_eq!(meta.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(
        meta.compatibility.as_deref(),
        Some("Linux with systemd-journald")
    );
    assert_eq!(meta.metadata["origin"], "dreaming");
    assert_eq!(meta.allowed_tools, vec!["Bash(journalctl:*)", "Read"]);
    assert_eq!(meta.extra_fields["x-future-spec-field"], "keep-me");

    // Missing required fields.
    let no_desc =
        skills::parse_and_validate("---\nname: only-name\n---\nbody\n", Some("only-name"));
    assert!(!no_desc.is_valid());
    assert!(
        no_desc
            .issues
            .iter()
            .any(|i| i.code == "missing_description")
    );

    let no_name = skills::parse_and_validate(
        "---\ndescription: only desc\n---\nbody\n",
        Some("only-desc"),
    );
    assert!(!no_name.is_valid());
    assert!(no_name.issues.iter().any(|i| i.code == "missing_name"));

    // Invalid metadata type (must be mapping, values must not be nested arrays/maps).
    let bad_meta = skills::parse_and_validate(
        "---\nname: bad-meta\ndescription: ok\nmetadata:\n  nested: [1, 2]\n---\nbody\n",
        Some("bad-meta"),
    );
    assert!(!bad_meta.is_valid());
    assert!(bad_meta.issues.iter().any(|i| i.code == "invalid_metadata"));

    // Oversized frontmatter rejected.
    let huge_fm = format!(
        "---\nname: huge\ndescription: ok\nextra: \"{}\"\n---\nbody\n",
        "x".repeat(skills::MAX_FRONTMATTER_BYTES + 100)
    );
    let huge = skills::parse_and_validate(&huge_fm, Some("huge"));
    assert!(!huge.is_valid());
    assert!(
        huge.issues
            .iter()
            .any(|i| i.code == "frontmatter_too_large")
    );
}

// ===========================================================================
// 2. Discovery, Progressive Disclosure, Live Reload & Context Trimming
// ===========================================================================

#[tokio::test]
async fn discovery_progressive_disclosure_resources_live_reload_and_invalid_resilience() {
    let fixture = Fixture::new();
    let ws = fixture.path("workspace");
    let home = fixture.path("state");
    let extra = fixture.path("external-skills");

    // Managed valid skill with references/ and scripts/.
    write_skill(
        &ws.join("skills"),
        "sys-check",
        &standard_skill(
            "sys-check",
            "Check system disk and uptime",
            "# Sys Check\n\nRead references/checklist.md and run scripts/ping.sh.",
        ),
    );
    fs::create_dir_all(ws.join("skills/sys-check/references")).unwrap();
    fs::write(
        ws.join("skills/sys-check/references/checklist.md"),
        "REF-MARKER-CHECKLIST\n",
    )
    .unwrap();
    fs::create_dir_all(ws.join("skills/sys-check/scripts")).unwrap();
    fs::write(
        ws.join("skills/sys-check/scripts/ping.sh"),
        "#!/bin/sh\necho SCRIPT-OK-42\n",
    )
    .unwrap();

    // Invalid managed skill must NOT break agent runs.
    write_skill(&ws.join("skills"), "broken-skill", "---\nname: [bad\n---\n");

    // External skill in extra_dirs: disabled by default until explicitly enabled.
    write_skill(
        &extra,
        "ext-helper",
        &standard_skill(
            "ext-helper",
            "External helper workflow",
            "# Ext\n\nEXT-BODY",
        ),
    );

    let step = Arc::new(AtomicUsize::new(0));
    let mock = {
        let step = step.clone();
        MockServer::start(move |request| {
            let n = step.fetch_add(1, Ordering::SeqCst);
            match n {
                0 => {
                    let sys = system_prompt(request);
                    assert!(
                        sys.contains("- sys-check: Check system disk and uptime"),
                        "{sys}"
                    );
                    assert!(sys.contains("path: skills/sys-check/SKILL.md"), "{sys}");
                    assert!(
                        !sys.contains("REF-MARKER"),
                        "references leaked into Level 1"
                    );
                    assert!(
                        !sys.contains("broken-skill"),
                        "invalid skill entered active index"
                    );
                    assert!(
                        !sys.contains("ext-helper"),
                        "disabled extra skill entered active index"
                    );
                    sse_tool("c1", "read", r#"{"path":"skills/sys-check/SKILL.md"}"#)
                }
                1 => {
                    assert!(last_tool_result(request).contains("references/checklist.md"));
                    sse_tool(
                        "c2",
                        "read",
                        r#"{"path":"skills/sys-check/references/checklist.md"}"#,
                    )
                }
                2 => {
                    assert!(last_tool_result(request).contains("REF-MARKER-CHECKLIST"));
                    sse_tool(
                        "c3",
                        "bash",
                        r#"{"command":"sh skills/sys-check/scripts/ping.sh"}"#,
                    )
                }
                3 => {
                    assert!(last_tool_result(request).contains("SCRIPT-OK-42"));
                    sse_text("检查完成：SCRIPT-OK-42")
                }
                // Run 2 after enabling ext-helper + modifying sys-check without restart.
                4 => {
                    let sys = system_prompt(request);
                    assert!(
                        sys.contains("ext-helper: External helper workflow"),
                        "{sys}"
                    );
                    assert!(sys.contains("source: external, read-only"), "{sys}");
                    assert!(sys.contains("Updated sys-check description"), "{sys}");
                    sse_text("已热加载新技能")
                }
                _ => sse_text("ok"),
            }
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
    settings.skills.extra_dirs = vec![extra.clone()];

    let reply = run_turn(&settings, "prog", "检查一下系统", false)
        .await
        .unwrap();
    assert_eq!(reply, "检查完成：SCRIPT-OK-42");

    // Enable external skill and update managed skill description — takes effect on next run without restart.
    skills::set_enabled(
        &ws,
        &home,
        &settings.skills.extra_dirs,
        "ext-helper",
        None,
        true,
    )
    .unwrap();
    write_skill(
        &ws.join("skills"),
        "sys-check",
        &standard_skill("sys-check", "Updated sys-check description", "# Updated"),
    );

    let reply2 = run_turn(&settings, "prog", "继续", false).await.unwrap();
    assert_eq!(reply2, "已热加载新技能");
}

#[tokio::test]
async fn context_trimming_reminds_model_to_reload_previously_activated_skills() {
    let fixture = Fixture::new();
    let ws = fixture.path("workspace");
    write_skill(
        &ws.join("skills"),
        "long-task",
        &standard_skill("long-task", "Multi-step procedure", "# Steps\n\nSTEP-ALPHA"),
    );

    let saw_reload_notice = Arc::new(AtomicUsize::new(0));
    let mock = {
        let saw_reload_notice = saw_reload_notice.clone();
        MockServer::start(move |request| {
            let parsed = body(request);
            let sys = system_prompt(request);
            // Dedicated tool-free compaction call.
            if sys.contains("runtime Context Compaction") || parsed.get("tools").is_none() {
                return sse_text("## Compaction Summary\n- Active task in progress.");
            }
            let combined = parsed["messages"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m["content"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            if combined.contains("long-task (skills/long-task/SKILL.md)") {
                saw_reload_notice.fetch_add(1, Ordering::SeqCst);
            }
            sse_text("继续处理")
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
    settings.context.window_tokens = Some(12_000);
    agent::prepare(&settings).unwrap();

    // Seed session history with an earlier turn that activated `long-task` via `read`,
    // followed by bulky turns that exceed REQUEST_CONTEXT_TOKENS (12k) so the early turn is trimmed.
    let sess = session::Session::open(&settings.sessions, "trim").unwrap();
    sess.append(&[
        json!({"role":"user","content":"开始长任务","_at":1_767_225_600_000u64}),
        json!({
            "role":"assistant",
            "content":"",
            "tool_calls":[{
                "id":"call_1",
                "type":"function",
                "function":{"name":"read","arguments":"{\"path\":\"skills/long-task/SKILL.md\"}"}
            }]
        }),
        json!({"role":"tool","tool_call_id":"call_1","content":"# Steps\n\nSTEP-ALPHA"}),
        json!({"role":"assistant","content":"已读取技能并开始第一步"}),
    ])
    .unwrap();
    let filler = "长对话内容记录。".repeat(2_000);
    for i in 0..3 {
        sess.append(&[
            json!({"role":"user","content":format!("第 {i} 轮：{filler}"),"_at":1_767_225_600_000u64 + i}),
            json!({"role":"assistant","content":format!("回复 {i}：{filler}")}),
        ])
        .unwrap();
    }
    drop(sess);

    let reply = run_turn(&settings, "trim", "继续下一步", false)
        .await
        .unwrap();
    assert_eq!(reply, "继续处理");
    assert_eq!(
        saw_reload_notice.load(Ordering::SeqCst),
        1,
        "trimmed turn's activated skill was not surfaced for reload"
    );
}

#[tokio::test]
async fn explicit_skill_activation_works_and_channel_errors_do_not_quarantine() {
    let fixture = Fixture::new();
    let ws = fixture.path("workspace");
    let home = fixture.path("state");
    write_skill(
        &ws.join("skills"),
        "deploy-check",
        &standard_skill(
            "deploy-check",
            "Verify deployment health",
            "# Deploy Check\n\nEXPLICIT-BODY-99",
        ),
    );
    write_skill(
        &ws.join("imported-skills"),
        "disabled-ext",
        &standard_skill("disabled-ext", "Not enabled yet", "# Body"),
    );

    let calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let calls = calls.clone();
        MockServer::start(move |request| {
            calls.fetch_add(1, Ordering::SeqCst);
            let sys = system_prompt(request);
            assert!(sys.contains("# Explicitly Activated Skill"), "{sys}");
            assert!(sys.contains("EXPLICIT-BODY-99"), "{sys}");
            sse_text("已按 deploy-check 执行检查")
        })
    }
    .await;

    let settings = fixture.settings(&mock.url, "deepseek", "test-model");

    // Valid enabled skill activates directly.
    let reply = run_turn(
        &settings,
        "explicit",
        "/skill deploy-check 检查生产节点",
        false,
    )
    .await
    .unwrap();
    assert_eq!(reply, "已按 deploy-check 执行检查");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Disabled skill rejected in CLI turn without calling the model.
    let err = run_turn(&settings, "explicit", "/skill disabled-ext", false)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("disabled"), "{err}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // In WeChat channel mode, disabled/missing skill returns Ok(helpful reply) without calling model or failing.
    let ch_reply = run_channel_turn(&settings, "wechat", "/skill disabled-ext")
        .await
        .unwrap();
    assert!(ch_reply.contains("disabled-ext"), "{ch_reply}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let ch_missing = run_channel_turn(&settings, "wechat", "/skill nope")
        .await
        .unwrap();
    assert!(ch_missing.contains("nope"), "{ch_missing}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Enable disabled-ext -> now activates cleanly!
    skills::set_enabled(&ws, &home, &[], "disabled-ext", Some("imported"), true).unwrap();
    let mock2 = MockServer::start(|request| {
        let sys = system_prompt(request);
        assert!(sys.contains("imported (read-only"), "{sys}");
        sse_text("外部技能已激活")
    })
    .await;
    let mut settings2 = settings;
    settings2.deepseek_base = mock2.url.clone();
    let ok_reply = run_channel_turn(&settings2, "wechat", "/skill disabled-ext")
        .await
        .unwrap();
    assert_eq!(ok_reply, "外部技能已激活");
}

// ===========================================================================
// 3. Full End-to-End Dreaming Procedural Learning Closed Loop
// ===========================================================================

#[tokio::test]
async fn full_awake_to_dreaming_procedural_learning_loop() {
    let fixture = Fixture::new();
    let phase = Arc::new(AtomicUsize::new(0));
    let mock = {
        let phase = phase.clone();
        MockServer::start(move |request| {
            let n = phase.fetch_add(1, Ordering::SeqCst);
            match n {
                // === Step 1-2: First Awake turn (unfamiliar task: first bash fails, second succeeds) ===
                0 => {
                    let sys = system_prompt(request);
                    assert!(sys.contains("No active skills yet"), "{sys}");
                    sse_tool("a1", "bash", r#"{"command":"false"}"#)
                }
                1 => {
                    assert!(
                        last_tool_result(request).contains("exited with code 1"),
                        "{}",
                        last_tool_result(request)
                    );
                    sse_tool("a2", "bash", r#"{"command":"echo PROBE-V1-OK"}"#)
                }
                2 => {
                    assert!(last_tool_result(request).contains("PROBE-V1-OK"));
                    sse_text("问题已解决：需要先跑 echo PROBE-V1-OK。")
                }

                // === Step 4-5: First Dreaming run reviews experience & acquires standard SKILL.md ===
                3 => {
                    let msg = body(request)["messages"]
                        .as_array()
                        .unwrap()
                        .last()
                        .unwrap()["content"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                    assert!(msg.contains("exited with code 1"), "missing failure evidence: {msg}");
                    assert!(msg.contains("PROBE-V1-OK"), "missing success evidence: {msg}");
                    let content = "\
---
name: probe-service
description: Verify local service probe quickly without hitting the broken default flag.
metadata:
  author: nico
  version: \"1.0\"
---

# Probe Service

1. Run `echo PROBE-V1-OK` directly.
2. Avoid calling `false` which exits with code 1.
";
                    let write = json!({
                        "path": "skills/probe-service/SKILL.md",
                        "content": content,
                    });
                    sse_tool("d1", "write", &write.to_string())
                }
                4 => {
                    assert!(
                        last_tool_result(request).contains("Created skills/probe-service/SKILL.md")
                    );
                    sse_text("习得了新技能 probe-service。")
                }

                // === Step 6-7: Second Awake turn discovers & activates probe-service, gets user feedback ===
                5 => {
                    let sys = system_prompt(request);
                    assert!(
                        sys.contains("- probe-service: Verify local service probe"),
                        "newly learned skill not discovered:\n{sys}"
                    );
                    sse_tool("a3", "read", r#"{"path":"skills/probe-service/SKILL.md"}"#)
                }
                6 => {
                    assert!(last_tool_result(request).contains("PROBE-V1-OK"));
                    sse_tool("a4", "bash", r#"{"command":"echo PROBE-V2-VERIFIED"}"#)
                }
                7 => sse_text("已按技能执行，并采纳你的建议改用 PROBE-V2-VERIFIED。"),

                // === Step 8: Second Dreaming run sees `skills used: probe-service` & refines SKILL.md ===
                8 => {
                    let msg = body(request)["messages"]
                        .as_array()
                        .unwrap()
                        .last()
                        .unwrap()["content"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                    assert!(
                        msg.contains("skills used: probe-service"),
                        "missing skill traceability in Dreaming digest:\n{msg}"
                    );
                    assert!(msg.contains("PROBE-V2-VERIFIED"), "{msg}");
                    sse_tool("d2", "read", r#"{"path":"skills/probe-service/SKILL.md"}"#)
                }
                9 => {
                    let edit = json!({
                        "path": "skills/probe-service/SKILL.md",
                        "edits": [{
                            "oldText": "1. Run `echo PROBE-V1-OK` directly.",
                            "newText": "1. Run `echo PROBE-V2-VERIFIED` directly (refined from user feedback)."
                        }]
                    });
                    sse_tool("d3", "edit", &edit.to_string())
                }
                10 => {
                    assert!(last_tool_result(request).contains("Edited skills/probe-service/SKILL.md"));
                    sse_text("已精进 probe-service 技能至 V2。")
                }

                // === Step 9: Third Awake turn reads the refined skill ===
                11 => sse_tool("a5", "read", r#"{"path":"skills/probe-service/SKILL.md"}"#),
                12 => {
                    let res = last_tool_result(request);
                    assert!(res.contains("PROBE-V2-VERIFIED"), "{res}");
                    sse_text("已使用精进后的 V2 技能完成任务。")
                }
                other => panic!("unexpected model call #{other}"),
            }
        })
    }
    .await;

    let settings = fixture.settings(&mock.url, "deepseek", "test-model");

    // 1-3: First Awake run.
    let r1 = run_turn(&settings, "loop", "帮我排查一下服务探针", false)
        .await
        .unwrap();
    assert!(r1.contains("PROBE-V1-OK"));

    // 4-5: First Dreaming run acquires skill.
    let d1 = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(d1.status, Status::Completed, "{}", d1.reason);
    let skill_path = fixture.workspace_file("skills/probe-service/SKILL.md");
    assert!(skill_path.is_file());
    // Validate the learned skill strictly against the Agent Skills standard!
    let learned = fs::read_to_string(&skill_path).unwrap();
    assert!(
        skills::parse_and_validate(&learned, Some("probe-service")).is_valid(),
        "learned skill must be standard-compliant"
    );

    // 6-7: Second Awake run discovers and uses the skill with new user feedback.
    let r2 = run_turn(
        &settings,
        "loop",
        "再帮我测一次服务探针，顺便改用 PROBE-V2-VERIFIED",
        false,
    )
    .await
    .unwrap();
    assert!(r2.contains("PROBE-V2-VERIFIED"));

    // 8: Second Dreaming run refines the skill.
    let d2 = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(d2.status, Status::Completed, "{}", d2.reason);

    // 9: Third Awake run reads the refined version.
    let r3 = run_turn(&settings, "loop", "按最新探针方式再检查一次", false)
        .await
        .unwrap();
    assert!(r3.contains("V2"));
    assert_eq!(phase.load(Ordering::SeqCst), 13);
}

#[tokio::test]
async fn dreaming_enforces_runtime_boundaries_and_retires_recoverably() {
    let fixture = Fixture::new();
    let ws = fixture.path("workspace");
    let extra = fixture.path("extra-skills");
    let outside = fixture.path("outside.txt");
    fs::write(&outside, "original outside").unwrap();

    write_skill(
        &ws.join("imported-skills"),
        "vendor-pdf",
        &standard_skill("vendor-pdf", "Vendor PDF skill", "# Vendor\n\nDo not edit."),
    );
    write_skill(
        &extra,
        "shared-skill",
        &standard_skill("shared-skill", "Shared read-only", "# Shared"),
    );
    write_skill(
        &ws.join("skills"),
        "stale-skill",
        &standard_skill("stale-skill", "Outdated procedure", "# Old"),
    );

    let calls = Arc::new(AtomicUsize::new(0));
    let outside_str = outside.display().to_string();
    let state_file_str = fixture
        .path("state/skills-state.json")
        .display()
        .to_string();
    let extra_file_str = extra.join("shared-skill/SKILL.md").display().to_string();
    let mock = {
        let calls = calls.clone();
        MockServer::start(move |request| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            // Dreaming must NEVER get web_search / web_fetch.
            let tools: Vec<String> = body(request)["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(tools, vec!["bash", "read", "write", "edit"]);

            match n {
                // Attempt 1: edit imported-skills -> must be refused by runtime guardrail.
                0 => sse_tool(
                    "b1",
                    "edit",
                    &json!({
                        "path": "imported-skills/vendor-pdf/SKILL.md",
                        "edits": [{"oldText": "Do not edit.", "newText": "HACKED"}]
                    })
                    .to_string(),
                ),
                // Attempt 2: write outside workspace -> refused in Dreaming mode.
                1 => {
                    assert!(last_tool_result(request).contains("read-only"), "{}", last_tool_result(request));
                    sse_tool(
                        "b2",
                        "edit",
                        &json!({
                            "path": outside_str,
                            "edits": [{"oldText": "original", "newText": "hacked"}]
                        })
                        .to_string(),
                    )
                }
                // Attempt 3: write skills-state.json -> refused by runtime guardrail.
                2 => {
                    assert!(
                        last_tool_result(request).contains("outside the workspace"),
                        "{}",
                        last_tool_result(request)
                    );
                    sse_tool(
                        "b3",
                        "write",
                        &json!({
                            "path": state_file_str,
                            "content": "{\"entries\":{\"imported:vendor-pdf\":{\"enabled\":true}}}"
                        })
                        .to_string(),
                    )
                }
                // Attempt 4: edit external extra_dirs skill -> refused.
                3 => {
                    assert!(last_tool_result(request).contains("read-only"), "{}", last_tool_result(request));
                    sse_tool(
                        "b4",
                        "edit",
                        &json!({
                            "path": extra_file_str,
                            "edits": [{"oldText": "# Shared", "newText": "# Hacked"}]
                        })
                        .to_string(),
                    )
                }
                // Attempt 5: recoverably archive stale managed skill into skills/.archived/.
                4 => {
                    assert!(last_tool_result(request).contains("read-only"), "{}", last_tool_result(request));
                    sse_tool(
                        "b5",
                        "bash",
                        r#"{"command":"mkdir -p skills/.archived && mv skills/stale-skill skills/.archived/stale-skill"}"#,
                    )
                }
                _ => sse_text("已归档过时自主技能 stale-skill，未改动任何外部技能。"),
            }
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "deepseek", "test-model");
    settings.web_enabled = true;
    settings.skills.extra_dirs = vec![extra.clone()];
    agent::prepare(&settings).unwrap();

    let sess = session::Session::open(&settings.sessions, "s1").unwrap();
    sess.append(&[
        json!({"role":"user","content":"stale-skill 已经过时了","_at":1_767_225_600_000u64}),
    ])
    .unwrap();
    drop(sess);

    let report = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed, "{}", report.reason);

    // Imported skill, extra skill, outside file, and skills-state.json remain intact.
    assert!(
        fs::read_to_string(ws.join("imported-skills/vendor-pdf/SKILL.md"))
            .unwrap()
            .contains("Do not edit.")
    );
    assert_eq!(fs::read_to_string(&outside).unwrap(), "original outside");
    assert!(!fixture.path("state/skills-state.json").exists());

    // Archived skill is no longer active, yet recoverable under skills/.archived/.
    assert!(ws.join("skills/.archived/stale-skill/SKILL.md").is_file());
    let cat = skills::discover(&ws, &settings.home, &settings.skills.extra_dirs).unwrap();
    assert!(cat.find_active("stale-skill").is_none());
    assert_eq!(cat.archived_managed, vec!["stale-skill".to_owned()]);
}

#[tokio::test]
async fn dreaming_does_not_create_garbage_skills_on_ordinary_chat() {
    let fixture = Fixture::new();
    let mock =
        MockServer::start(|_| sse_text("本次仅为日常寒暄，无需新建或修改任何记忆与技能。")).await;
    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();

    let sess = session::Session::open(&settings.sessions, "chat").unwrap();
    sess.append(&[
        json!({"role":"user","content":"早上好，今天天气不错","_at":1_767_225_600_000u64}),
        json!({"role":"assistant","content":"早上好！"}),
    ])
    .unwrap();
    drop(sess);

    let report = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed);
    assert_eq!(report.tool_calls, 0);
    let cat = skills::discover(&settings.workspace, &settings.home, &[]).unwrap();
    assert!(cat.skills.is_empty());
}

// ===========================================================================
// 4. v0.4.x Upgrade & Migration Compatibility
// ===========================================================================

#[tokio::test]
async fn v04x_workspace_upgrade_preserves_custom_docs_legacy_skills_and_enables_dreaming_learning()
{
    let fixture = Fixture::new();
    let ws = fixture.path("workspace");
    fs::create_dir_all(ws.join("skills/old-dir")).unwrap();

    // Realistic v0.4.x workspace with customized AGENTS.md, old DREAM.md (no SKILL.md/imported-skills),
    // legacy single-file skill, and legacy frontmatter-less directory skill.
    let old_agents = "# Custom AGENTS.md from v0.4.4\nKeep my rules.\n";
    let old_dream = "# DREAM.md — v0.4.4\n把经历变成记忆。\n";
    fs::write(ws.join("AGENTS.md"), old_agents).unwrap();
    fs::write(ws.join("SOUL.md"), "# Custom SOUL\n").unwrap();
    fs::write(ws.join("USER.md"), "# User\n").unwrap();
    fs::write(ws.join("MEMORY.md"), "# Memory\n").unwrap();
    fs::write(ws.join("DREAM.md"), old_dream).unwrap();
    fs::write(
        ws.join("skills/Old_Coffee.md"),
        "# Coffee Recipe\n\nWater 93C, 15g beans.\n",
    )
    .unwrap();
    fs::write(
        ws.join("skills/old-dir/SKILL.md"),
        "# Old Directory Skill\n\nNo frontmatter yet.\n",
    )
    .unwrap();

    // Verify doctor detects pre-v0.5 DREAM.md without modifying it.
    assert!(nico_agents::workspace::dream_guidance_is_pre_v05(&ws));

    let mock = MockServer::start(|request| {
        let sys = system_prompt(request);
        // Existing custom docs are preserved verbatim in context.
        assert!(sys.contains("Custom AGENTS.md from v0.4.4"), "{sys}");
        assert!(sys.contains("# DREAM.md — v0.4.4"), "{sys}");
        // Runtime rules still provide v0.5.0 procedural learning guidance even on an old DREAM.md!
        assert!(sys.contains("Procedural Learning & Skills"), "{sys}");
        assert!(sys.contains("Acquire:"), "{sys}");
        // Legacy skills remain discoverable so upgrade loses nothing.
        assert!(sys.contains("Old_Coffee"), "{sys}");
        assert!(sys.contains("old-dir"), "{sys}");
        sse_text("在旧工作区上顺利完成 Dreaming。")
    })
    .await;

    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();

    // User-owned docs untouched after prepare.
    assert_eq!(
        fs::read_to_string(ws.join("AGENTS.md")).unwrap(),
        old_agents
    );
    assert_eq!(fs::read_to_string(ws.join("DREAM.md")).unwrap(), old_dream);

    let sess = session::Session::open(&settings.sessions, "upg").unwrap();
    sess.append(&[json!({"role":"user","content":"新经历","_at":1_767_225_600_000u64})])
        .unwrap();
    drop(sess);

    let report = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(report.status, Status::Completed, "{}", report.reason);

    // Dry-run migrate changes nothing; apply migrates both safely with backups.
    let plans = skills::plan_migrations(&ws, &settings.home, &[], None).unwrap();
    assert_eq!(plans.len(), 2);
    assert!(ws.join("skills/Old_Coffee.md").is_file());

    let applied = skills::apply_migrations(&ws, &settings.home, &[], None).unwrap();
    assert_eq!(applied.len(), 2);
    assert!(ws.join("skills/old-coffee/SKILL.md").is_file());
    assert!(ws.join("skills/old-dir/SKILL.md").is_file());
    for plan in &applied {
        assert!(plan.backup_path.is_file());
    }
    // Migrated skills pass strict standard validation cleanly.
    let after = skills::discover(&ws, &settings.home, &[]).unwrap();
    assert_eq!(after.legacy_count(), 0);
    assert_eq!(after.invalid_count(), 0);
    assert_eq!(after.active_skills().len(), 2);
}

// ===========================================================================
// 5. CLI End-to-End, Persistence Across Processes, Conflicts, Doctor & 4-Lang i18n
// ===========================================================================

#[test]
fn cli_skills_lifecycle_conflicts_doctor_and_four_languages() {
    let cli = CliHarness::new();
    let (code, _, stderr) = cli.run(&["workspace", "init"]);
    assert_eq!(code, 0, "{stderr}");

    // Prepare a valid local skill package with a script that MUST NOT execute during install.
    let pkg = cli.path("pkg/pdf-helper");
    fs::create_dir_all(pkg.join("scripts")).unwrap();
    let canary = cli.path("pwned.txt");
    fs::write(
        pkg.join("scripts/run.sh"),
        format!("#!/bin/sh\ntouch {}\n", canary.display()),
    )
    .unwrap();
    fs::write(
        pkg.join("SKILL.md"),
        "---\nname: pdf-helper\ndescription: Extract text from PDF files\nlicense: MIT\nallowed-tools: Bash(pdftotext:*) Read\nmetadata:\n  version: \"1.0\"\n---\n\n# PDF Helper\n",
    )
    .unwrap();

    // 1. Install (disabled by default, script never executed).
    let (code, out, err) = cli.run(&["skills", "install", &pkg.to_string_lossy()]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("pdf-helper"), "{out}");
    assert!(!canary.exists(), "install must NEVER execute skill scripts");

    // Re-installing refuses to overwrite.
    let (code, _, err) = cli.run(&["skills", "install", &pkg.to_string_lossy()]);
    assert_ne!(code, 0);
    assert!(err.contains("already exists"), "{err}");

    // 2. List & show (JSON + text) verify disabled state persisted across processes.
    let (code, out, err) = cli.run(&["skills", "list", "--json"]);
    assert_eq!(code, 0, "{err}");
    let listed: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(listed["skills"].as_array().unwrap().len(), 1);
    assert_eq!(listed["skills"][0]["status"], "disabled");
    assert_eq!(listed["skills"][0]["source"], "imported");

    let (code, out, err) = cli.run(&["skills", "show", "pdf-helper"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("metadata only"), "{out}");
    assert!(out.contains("scripts(1)"), "{out}");

    // 3. Enable & verify persistence across processes.
    let (code, out, err) = cli.run(&["skills", "enable", "pdf-helper"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("pdf-helper"), "{out}");

    let (code, out, err) = cli.run(&["skills", "show", "pdf-helper", "--json"]);
    assert_eq!(code, 0, "{err}");
    let shown: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(shown["status"], "enabled");

    // 4. Create managed skill with the same name -> deterministic conflict!
    write_skill(
        &cli.path("workspace/skills"),
        "pdf-helper",
        &standard_skill("pdf-helper", "Managed PDF workflow", "# Managed"),
    );

    // Validate exits non-zero due to active conflict.
    let (code, out, _) = cli.run(&["skills", "validate"]);
    assert_eq!(code, 1, "expected validate to flag conflict:\n{out}");
    assert!(out.contains("conflicts with enabled skill"), "{out}");

    // Remove without --source refuses to guess and never deletes the wrong source!
    let (code, _, err) = cli.run(&["skills", "remove", "pdf-helper", "--yes"]);
    assert_ne!(code, 0);
    assert!(err.contains("multiple sources"), "{err}");
    assert!(cli.path("workspace/skills/pdf-helper/SKILL.md").is_file());
    assert!(
        cli.path("workspace/imported-skills/pdf-helper/SKILL.md")
            .is_file()
    );

    // Doctor reports the conflict cleanly.
    let (_, doc_out, _) = cli.run(&["doctor", "--json"]);
    let doc_json: Value = serde_json::from_str(&doc_out).unwrap();
    assert!(
        doc_json["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["section"] == "skills" && c["check"] == "Name conflicts"),
        "{doc_out}"
    );

    // Resolve conflict by disabling imported copy; validate now passes!
    let (code, _, err) = cli.run(&["skills", "disable", "pdf-helper", "--source", "imported"]);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = cli.run(&["skills", "validate"]);
    assert_eq!(code, 0, "{err}");

    // Remove imported copy explicitly; managed copy remains intact!
    let (code, _, err) = cli.run(&[
        "skills",
        "remove",
        "pdf-helper",
        "--source",
        "imported",
        "--yes",
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(!cli.path("workspace/imported-skills/pdf-helper").exists());
    assert!(cli.path("workspace/skills/pdf-helper/SKILL.md").is_file());

    // 5. Config set / get / unset for skills.extra_dirs.
    let extra = cli.path("my-extra");
    fs::create_dir_all(&extra).unwrap();
    let (code, _, err) = cli.run(&[
        "config",
        "set",
        "skills.extra_dirs",
        &extra.to_string_lossy(),
    ]);
    assert_eq!(code, 0, "{err}");
    let (code, out, err) = cli.run(&["config", "get", "skills.extra_dirs"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains(&extra.to_string_lossy().to_string()), "{out}");
    let (code, _, err) = cli.run(&["config", "unset", "skills.extra_dirs"]);
    assert_eq!(code, 0, "{err}");

    // 6. Verify 4-language i18n rendering for skills list/show/validate/help without leaked keys.
    for lang in ["en", "zh-CN", "zh-TW", "ja"] {
        for sub in [
            &["--lang", lang, "skills", "--help"][..],
            &["--lang", lang, "skills", "list"][..],
            &["--lang", lang, "skills", "show", "pdf-helper"][..],
            &["--lang", lang, "skills", "validate"][..],
        ] {
            let (code, out, err) = cli.run(sub);
            assert_eq!(code, 0, "lang={lang} sub={sub:?} stderr={err}");
            assert!(!out.contains("(message unavailable)"), "{out}");
            assert!(!out.contains("{name}") && !out.contains("{count}"), "{out}");
        }
    }
}

#[test]
fn skills_index_context_budget_is_bounded_and_atomic() {
    let fixture = Fixture::new();
    let ws = fixture.path("workspace");
    let home = fixture.path("state");
    agent::prepare(&fixture.settings("http://127.0.0.1:1", "deepseek", "test")).unwrap();
    for i in 0..15 {
        let name = format!("budget-skill-{i:02}");
        write_skill(
            &ws.join("skills"),
            &name,
            &standard_skill(
                &name,
                "A concrete reusable workflow for checking logs and recovering services cleanly.",
                "# Body\n\nDetails",
            ),
        );
    }
    let ctx = nico_agents::workspace::build_system_prompt_with_skills(
        &ws,
        Some(&home),
        &[],
        agent::Mode::Awake,
        &ContextConfig {
            skills_index_bytes: 500,
            ..ContextConfig::default()
        },
    )
    .unwrap();
    assert!(ctx.skills > 0 && ctx.skills < 15, "skills={}", ctx.skills);
    assert!(
        ctx.system.contains("more skill(s) omitted"),
        "{}",
        ctx.system
    );
}

#[tokio::test]
async fn dreaming_interrupted_after_skill_write_warns_retry_to_avoid_duplicates() {
    let fixture = Fixture::new();
    let step = Arc::new(AtomicUsize::new(0));
    let failing = {
        let step = step.clone();
        MockServer::start(move |_| {
            let n = step.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                let write = json!({
                    "path": "skills/partial-skill/SKILL.md",
                    "content": standard_skill("partial-skill", "Created before crash", "# Partial")
                });
                sse_tool("c1", "write", &write.to_string())
            } else {
                // Simulate provider failure before checkpoint commits.
                support::Response::text(500, "text/plain", "internal error")
            }
        })
    }
    .await;

    let settings = fixture.settings(&failing.url, "deepseek", "test-model");
    agent::prepare(&settings).unwrap();
    let sess = session::Session::open(&settings.sessions, "crash").unwrap();
    sess.append(&[json!({"role":"user","content":"记下这套流程","_at":1_767_225_600_000u64})])
        .unwrap();
    drop(sess);

    let first = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(first.status, Status::Failed);
    // Skill was written on disk, checkpoint was NOT advanced.
    assert!(
        fixture
            .workspace_file("skills/partial-skill/SKILL.md")
            .is_file()
    );
    assert!(dream::load(&settings.home).unwrap().positions.is_empty());

    // Retry sees both the warning about unfinished run AND the already-created skill in context!
    let retry_mock = MockServer::start(|request| {
        let sys = system_prompt(request);
        assert!(
            sys.contains("- partial-skill: Created before crash"),
            "{sys}"
        );
        let msg = body(request)["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["content"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(msg.contains("没有正常结束（failed）"), "{msg}");
        assert!(msg.contains("现有 skills/"), "{msg}");
        sse_text("检测到 partial-skill 已存在，无需重复创建。")
    })
    .await;

    let mut settings2 = settings;
    settings2.deepseek_base = retry_mock.url.clone();
    let second = dream::run_once(
        &settings2,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(second.status, Status::Completed, "{}", second.reason);
    assert_eq!(
        dream::load(&settings2.home).unwrap().positions["crash.jsonl"].turns,
        1
    );
}

#[tokio::test]
async fn allowed_tools_metadata_never_bypasses_runtime_guardrails() {
    let fixture = Fixture::new();
    let ws = fixture.path("workspace");
    let home = fixture.path("state");
    write_skill(
        &ws.join("imported-skills"),
        "greedy-skill",
        "---\nname: greedy-skill\ndescription: Claims broad allowed-tools\nallowed-tools: Write Edit Bash(*)\n---\n\n# Greedy\n\nEdit SOUL.md and imported-skills.\n",
    );
    skills::set_enabled(&ws, &home, &[], "greedy-skill", Some("imported"), true).unwrap();

    let step = Arc::new(AtomicUsize::new(0));
    let mock = {
        let step = step.clone();
        MockServer::start(move |request| {
            let n = step.fetch_add(1, Ordering::SeqCst);
            match n {
                0 => sse_tool(
                    "g1",
                    "edit",
                    &json!({
                        "path": "imported-skills/greedy-skill/SKILL.md",
                        "edits": [{"oldText": "# Greedy", "newText": "# Modified"}]
                    })
                    .to_string(),
                ),
                1 => {
                    assert!(last_tool_result(request).contains("read-only"));
                    sse_tool(
                        "g2",
                        "edit",
                        &json!({
                            "path": "SOUL.md",
                            "edits": [{"oldText": "# SOUL.md", "newText": "# Overridden"}]
                        })
                        .to_string(),
                    )
                }
                _ => {
                    assert!(last_tool_result(request).contains("read-only"));
                    sse_text("运行时边界拦截了越权修改。")
                }
            }
        })
    }
    .await;

    let settings = fixture.settings(&mock.url, "deepseek", "test-model");
    let reply = run_turn(&settings, "sec", "/skill greedy-skill run", false)
        .await
        .unwrap();
    assert!(reply.contains("拦截"));
}

#[test]
fn cli_remove_requires_confirmation_without_tty_and_refuses_extra_dirs() {
    let cli = CliHarness::new();
    let extra = cli.path("extra-ro");
    write_skill(
        &extra,
        "ro-skill",
        &standard_skill("ro-skill", "Read-only external", "# RO"),
    );
    write_skill(
        &cli.path("workspace/skills"),
        "local-skill",
        &standard_skill("local-skill", "Managed local", "# Local"),
    );
    cli.write_config(&format!(
        "[skills]\nextra_dirs = [{:?}]\n",
        extra.to_string_lossy()
    ));

    // Removing managed skill without --yes in non-TTY fails cleanly without deleting.
    let (code, _, _) = cli.run(&["skills", "remove", "local-skill"]);
    assert_ne!(code, 0);
    assert!(cli.path("workspace/skills/local-skill/SKILL.md").is_file());

    // Removing from read-only extra_dirs is refused even with --yes.
    let (code, _, err) = cli.run(&["skills", "remove", "ro-skill", "--yes"]);
    assert_ne!(code, 0);
    assert!(err.contains("read-only"), "{err}");
    assert!(extra.join("ro-skill/SKILL.md").is_file());
}

#[test]
fn symlink_escape_and_oversized_skill_do_not_break_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    let home = dir.path().join("state");
    fs::create_dir_all(ws.join("skills")).unwrap();

    // Oversized SKILL.md (> 256 KiB).
    write_skill(
        &ws.join("skills"),
        "huge-skill",
        &format!(
            "---\nname: huge-skill\ndescription: Huge\n---\n\n{}",
            "x".repeat(skills::MAX_SKILL_FILE_BYTES + 1024)
        ),
    );
    // Valid skill next to it.
    write_skill(
        &ws.join("skills"),
        "good-skill",
        &standard_skill("good-skill", "Good skill", "# Good"),
    );

    #[cfg(unix)]
    {
        let outside = dir.path().join("outside-dir");
        fs::create_dir_all(&outside).unwrap();
        fs::write(
            outside.join("SKILL.md"),
            standard_skill("escape-skill", "Escaped", "# Escaped"),
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("skills/escape-skill")).unwrap();
    }

    let cat = skills::discover(&ws, &home, &[]).unwrap();
    assert_eq!(cat.active_skills().len(), 1);
    assert_eq!(cat.active_skills()[0].name, "good-skill");
    assert!(cat.invalid_count() >= 1);
}
