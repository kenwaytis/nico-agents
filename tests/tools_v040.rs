//! Comprehensive unit & integration verification for Nico Agents v0.4.0
//! general-purpose tools (`bash`, `read`, `write`, `edit`), multimodal tool
//! results, legacy session compatibility, and Dreaming bash cancellation.

mod support;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use nico_agents::{
    agent::{self, run_turn},
    dream::{self, Status, Trigger},
    runtime::Activity,
    session,
    tools::{Policy, Store},
};
use serde_json::json;
use std::{
    fs,
    io::Cursor,
    path::Path,
    sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use support::{
    Fixture, MockServer, Response, body, last_tool_result, sse_data, sse_text, sse_tool,
};

fn make_store(workspace: &Path, sessions: &Path, supports_vision: bool) -> Store {
    fs::create_dir_all(workspace).unwrap();
    fs::create_dir_all(sessions).unwrap();
    Store::open(
        workspace,
        sessions,
        Policy {
            allow_write: true,
            supports_vision,
            model_label: if supports_vision {
                "openai/gpt-5".to_owned()
            } else {
                "deepseek/deepseek-chat".to_owned()
            },
        },
    )
    .unwrap()
}

fn make_png_bytes(w: u32, h: u32) -> Vec<u8> {
    let mut img = RgbaImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255]);
    }
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(img)
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn write_openai_credentials(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let exp = nico_agents::openai::now_ms() / 1000 + 3600;
    let payload = json!({
        "https://api.openai.com/auth": {"chatgpt_account_id": "acct"},
        "exp": exp
    });
    let token = format!(
        "header.{}.signature",
        URL_SAFE_NO_PAD.encode(payload.to_string())
    );
    let value = json!({
        "access_token": token,
        "refresh_token": "refresh",
        "expires_at": nico_agents::openai::now_ms() + 3_600_000
    });
    nico_agents::auth::write_private(dir, "openai.json", &serde_json::to_vec(&value).unwrap())
        .unwrap();
}

#[cfg(unix)]
fn pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: kill with signal 0 only checks process existence.
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        // Also ensure it is not a zombie on Linux.
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some(after_comm) = stat.rsplit_once(')')
            && after_comm.1.trim_start().starts_with('Z')
        {
            return false;
        }
        true
    } else {
        false
    }
}

// ===========================================================================
// 1. BASH TESTS
// ===========================================================================

#[tokio::test]
async fn bash_basic_stdout_stderr_exit_code_and_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let store = make_store(&ws, &dir.path().join("sessions"), false);

    // Normal execution & workspace cwd.
    let pwd = store
        .execute("bash", &json!({"command": "pwd"}).to_string(), None)
        .await
        .unwrap();
    assert!(!pwd.is_error);
    assert_eq!(
        Path::new(pwd.text.trim()).canonicalize().unwrap(),
        ws.canonicalize().unwrap()
    );

    // Combined stdout + stderr.
    let both = store
        .execute(
            "bash",
            &json!({"command": "echo out_line; echo err_line >&2"}).to_string(),
            None,
        )
        .await
        .unwrap();
    assert!(!both.is_error);
    assert!(both.text.contains("out_line"), "{}", both.text);
    assert!(both.text.contains("err_line"), "{}", both.text);

    // Non-zero exit code returns recoverable ToolOutput (is_error = true), not Err.
    let fail = store
        .execute(
            "bash",
            &json!({"command": "echo failing >&2; exit 42"}).to_string(),
            None,
        )
        .await
        .unwrap();
    assert!(fail.is_error);
    assert!(fail.text.contains("failing"), "{}", fail.text);
    assert!(
        fail.text.contains("Command exited with code 42"),
        "{}",
        fail.text
    );
}

#[tokio::test]
async fn bash_shell_state_is_isolated_while_filesystem_persists() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let store = make_store(&ws, &dir.path().join("sessions"), false);

    // Change cwd and export shell var + create a file in call 1.
    store
        .execute(
            "bash",
            &json!({"command": "export NICO_TEMP_VAR=hello; echo persisted > marker.txt; cd /tmp"})
                .to_string(),
            None,
        )
        .await
        .unwrap();

    // Call 2 must NOT inherit cwd or exported shell variable, but sees marker.txt.
    let check = store
        .execute(
            "bash",
            &json!({"command": "printf 'var=%s|file=%s|cwd=%s' \"${NICO_TEMP_VAR:-unset}\" \"$(cat marker.txt)\" \"$(pwd)\""}).to_string(),
            None,
        )
        .await
        .unwrap();
    assert!(!check.is_error, "{}", check.text);
    assert!(check.text.contains("var=unset|"), "{}", check.text);
    assert!(check.text.contains("file=persisted|"), "{}", check.text);
    assert!(
        check
            .text
            .contains(&format!("cwd={}", ws.canonicalize().unwrap().display())),
        "{}",
        check.text
    );
}

#[tokio::test]
async fn bash_strips_sensitive_env_vars() {
    let dir = tempfile::tempdir().unwrap();
    let store = make_store(&dir.path().join("ws"), &dir.path().join("sessions"), false);

    // SAFETY: test-local env mutation for auditing check.
    unsafe {
        std::env::set_var("DEEPSEEK_API_KEY", "sk-secret-must-not-leak");
        std::env::set_var("NICO_TEST_TOKEN", "tok-must-not-leak");
    }
    let out = store
        .execute(
            "bash",
            &json!({"command": "printf 'ds=%s|nt=%s' \"${DEEPSEEK_API_KEY:-none}\" \"${NICO_TEST_TOKEN:-none}\""}).to_string(),
            None,
        )
        .await
        .unwrap();
    unsafe {
        std::env::remove_var("DEEPSEEK_API_KEY");
        std::env::remove_var("NICO_TEST_TOKEN");
    }
    assert_eq!(out.text, "ds=none|nt=none");
}

#[cfg(unix)]
#[tokio::test]
async fn bash_timeout_and_cancellation_kill_child_process_group() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let store = make_store(&ws, &dir.path().join("sessions"), false);

    // 1. Timeout kills grandchild process.
    let pid_file = ws.join("child.pid");
    let cmd = format!("sleep 60 & echo $! > '{}'; wait", pid_file.display());
    let timed = store
        .execute(
            "bash",
            &json!({"command": cmd, "timeout": 0.4}).to_string(),
            None,
        )
        .await
        .unwrap();
    assert!(timed.is_error);
    assert!(timed.text.contains("timed out"), "{}", timed.text);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let child_pid: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        !pid_alive(child_pid),
        "grandchild process {child_pid} survived timeout"
    );

    // 2. Runtime Activity cancellation kills grandchild process.
    let pid_file2 = ws.join("child2.pid");
    let activity = Activity::new();
    let mark = activity.mark();
    let cancel_cmd = format!("sleep 60 & echo $! > '{}'; wait", pid_file2.display());
    let cancel_args = json!({"command": cancel_cmd, "timeout": 30}).to_string();
    let cancel_token = (activity.clone(), mark);
    let cancel_fut = store.execute("bash", &cancel_args, Some(&cancel_token));
    let poker = async {
        tokio::time::sleep(Duration::from_millis(250)).await;
        activity.poke();
    };
    let (res, _) = tokio::join!(cancel_fut, poker);
    let err = res.unwrap_err().to_string();
    assert!(err.contains("run cancelled"), "{err}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let child_pid2: i32 = fs::read_to_string(&pid_file2)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        !pid_alive(child_pid2),
        "grandchild process {child_pid2} survived cancellation"
    );
}

#[tokio::test]
async fn bash_truncates_large_output_and_saves_readable_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = make_store(&dir.path().join("ws"), &dir.path().join("sessions"), false);

    let out = store
        .execute(
            "bash",
            &json!({"command": "for i in $(seq 1 3000); do echo \"row-$i-payload-0123456789\"; done"})
                .to_string(),
            None,
        )
        .await
        .unwrap();
    assert!(!out.is_error);
    assert!(out.text.contains("row-3000-payload"), "{}", out.text);
    assert!(out.text.contains("Full output: "), "{}", out.text);
    let path_str = out
        .text
        .split("Full output: ")
        .nth(1)
        .unwrap()
        .trim_end_matches(']')
        .trim();
    assert!(
        Path::new(path_str).is_file(),
        "temp file missing: {path_str}"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path_str).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "bash temp output file must be private 0600");
    }

    // The full output temp file can be inspected via `read`.
    let head = store
        .execute(
            "read",
            &json!({"path": path_str, "offset": 1, "limit": 3}).to_string(),
            None,
        )
        .await
        .unwrap();
    assert!(head.text.contains("row-1-payload"), "{}", head.text);
    let _ = fs::remove_file(path_str);
}

// ===========================================================================
// 2. READ TESTS
// ===========================================================================

#[tokio::test]
async fn read_supports_relative_absolute_utf8_pagination_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let outside = dir.path().join("outside.txt");
    let store = make_store(&ws, &dir.path().join("sessions"), false);

    let lines: String = (1..=30).map(|i| format!("第{i}行 こんにちは\n")).collect();
    fs::write(ws.join("notes.md"), &lines).unwrap();
    fs::write(&outside, "external absolute content\n").unwrap();

    // Relative path with pagination.
    let page = store
        .execute(
            "read",
            &json!({"path": "notes.md", "offset": 5, "limit": 3}).to_string(),
            None,
        )
        .await
        .unwrap();
    assert!(
        page.text
            .starts_with("第5行 こんにちは\n第6行 こんにちは\n第7行 こんにちは")
    );
    assert!(
        page.text.contains("Use offset=8 to continue"),
        "{}",
        page.text
    );

    // Absolute path outside workspace works under OS permissions.
    let abs = store
        .execute(
            "read",
            &json!({"path": outside.to_string_lossy()}).to_string(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(abs.text, "external absolute content");

    // Missing file, directory, binary file.
    assert!(
        store
            .execute("read", r#"{"path":"no-such-file.txt"}"#, None)
            .await
            .is_err()
    );
    fs::create_dir_all(ws.join("subdir")).unwrap();
    let dir_err = store
        .execute("read", r#"{"path":"subdir"}"#, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(dir_err.contains("is a directory"), "{dir_err}");

    fs::write(ws.join("bin.dat"), b"\x7fELF\x02\x01\x01\x00binary").unwrap();
    let bin_err = store
        .execute("read", r#"{"path":"bin.dat"}"#, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(bin_err.contains("binary"), "{bin_err}");
}

#[tokio::test]
async fn read_image_returns_multimodal_attachment_and_degrades_without_vision() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let sessions = dir.path().join("sessions");
    let png = make_png_bytes(64, 48);

    // Vision-capable store returns native ImageAttachment.
    let vision_store = make_store(&ws, &sessions, true);
    fs::write(ws.join("sample.png"), &png).unwrap();
    let res = vision_store
        .execute("read", r#"{"path":"sample.png"}"#, None)
        .await
        .unwrap();
    assert!(!res.is_error);
    assert!(
        res.text.contains("Read image file [image/png]"),
        "{}",
        res.text
    );
    assert_eq!(res.images.len(), 1);
    assert_eq!(res.images[0].mime_type, "image/png");
    assert!(!res.images[0].data.is_empty());

    // Text-only store returns clear recoverable error (is_error = true, no image).
    let text_store = make_store(&ws, &sessions, false);
    let fallback = text_store
        .execute("read", r#"{"path":"sample.png"}"#, None)
        .await
        .unwrap();
    assert!(fallback.is_error);
    assert!(fallback.images.is_empty());
    assert!(
        fallback.text.contains("does not support image inputs"),
        "{}",
        fallback.text
    );
}

// ===========================================================================
// 3. WRITE TESTS
// ===========================================================================

#[tokio::test]
async fn write_creates_files_parents_empty_and_refuses_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let store = make_store(&ws, &dir.path().join("sessions"), false);

    // Create with nested parent directories.
    let created = store
        .execute(
            "write",
            r#"{"path":"a/b/c.txt","content":"你好 UTF-8\n"}"#,
            None,
        )
        .await
        .unwrap();
    assert!(
        created.text.contains("Created a/b/c.txt"),
        "{}",
        created.text
    );
    assert_eq!(
        fs::read_to_string(ws.join("a/b/c.txt")).unwrap(),
        "你好 UTF-8\n"
    );

    // Empty file.
    store
        .execute("write", r#"{"path":"empty.txt","content":""}"#, None)
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(ws.join("empty.txt")).unwrap(), "");

    // Existing file must NOT be overwritten.
    let err = store
        .execute(
            "write",
            r#"{"path":"a/b/c.txt","content":"overwrite"}"#,
            None,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("already exists"), "{err}");
    assert_eq!(
        fs::read_to_string(ws.join("a/b/c.txt")).unwrap(),
        "你好 UTF-8\n"
    );
}

#[test]
fn write_concurrent_creation_allows_exactly_one_winner() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let sessions = dir.path().join("sessions");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&sessions).unwrap();

    let threads = 8;
    let barrier = Arc::new(Barrier::new(threads));
    let wins = Arc::new(AtomicUsize::new(0));
    let handles: Vec<_> = (0..threads)
        .map(|i| {
            let ws = ws.clone();
            let sessions = sessions.clone();
            let barrier = barrier.clone();
            let wins = wins.clone();
            std::thread::spawn(move || {
                let store = make_store(&ws, &sessions, false);
                let rt = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap();
                barrier.wait();
                let res = rt.block_on(store.execute(
                    "write",
                    &json!({"path": "race.txt", "content": format!("winner-{i}")}).to_string(),
                    None,
                ));
                if res.is_ok() {
                    wins.fetch_add(1, Ordering::SeqCst);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(
        wins.load(Ordering::SeqCst),
        1,
        "O_CREAT|O_EXCL must allow exactly one creator"
    );
}

// ===========================================================================
// 4. EDIT TESTS
// ===========================================================================

#[tokio::test]
async fn edit_single_multi_validation_crlf_bom_permissions_and_diff() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let store = make_store(&ws, &dir.path().join("sessions"), false);

    // Single + multi replacement + diff output.
    let file = ws.join("doc.txt");
    fs::write(&file, "alpha\nbeta\ngamma\ndelta\n").unwrap();
    let out = store
        .execute(
            "edit",
            &json!({
                "path": "doc.txt",
                "edits": [
                    {"oldText": "alpha", "newText": "ALPHA"},
                    {"oldText": "delta", "newText": "DELTA"}
                ]
            })
            .to_string(),
            None,
        )
        .await
        .unwrap();
    assert!(out.text.contains("2 replacements"), "{}", out.text);
    assert!(out.text.contains("-1 alpha"), "{}", out.text);
    assert!(out.text.contains("+1 ALPHA"), "{}", out.text);
    assert!(out.text.contains("+4 DELTA"), "{}", out.text);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "ALPHA\nbeta\ngamma\nDELTA\n"
    );

    // Partial failure (edit 0 matches, edit 1 fails) writes NOTHING.
    let before = fs::read_to_string(&file).unwrap();
    let err = store
        .execute(
            "edit",
            &json!({
                "path": "doc.txt",
                "edits": [
                    {"oldText": "ALPHA", "newText": "SHOULD_NOT_WRITE"},
                    {"oldText": "missing", "newText": "x"}
                ]
            })
            .to_string(),
            None,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("edits[1]"), "{err}");
    assert_eq!(fs::read_to_string(&file).unwrap(), before);

    // Duplicate match rejected.
    fs::write(ws.join("dup.txt"), "foo\nbar\nfoo\n").unwrap();
    let dup_err = store
        .execute(
            "edit",
            &json!({"path": "dup.txt", "edits": [{"oldText": "foo", "newText": "baz"}]})
                .to_string(),
            None,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(dup_err.contains("2 occurrences"), "{dup_err}");

    // Overlapping edits rejected with zero writes.
    fs::write(ws.join("ov.txt"), "abcdef\n").unwrap();
    let ov_err = store
        .execute(
            "edit",
            &json!({
                "path": "ov.txt",
                "edits": [
                    {"oldText": "abcd", "newText": "X"},
                    {"oldText": "cdef", "newText": "Y"}
                ]
            })
            .to_string(),
            None,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(ov_err.contains("overlap"), "{ov_err}");
    assert_eq!(fs::read_to_string(ws.join("ov.txt")).unwrap(), "abcdef\n");

    // No fuzzy matching: curly quote does NOT match straight quote.
    fs::write(ws.join("exact.txt"), "don\u{2019}t guess\n").unwrap();
    assert!(
        store
            .execute(
                "edit",
                &json!({"path": "exact.txt", "edits": [{"oldText": "don't guess", "newText": "nope"}]})
                    .to_string(),
                None,
            )
            .await
            .is_err()
    );

    // UTF-8 BOM + CRLF preservation + Unix permissions preservation.
    let crlf_path = ws.join("crlf.sh");
    fs::write(&crlf_path, "\u{feff}line1\r\nline2\r\nline3\r\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&crlf_path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    store
        .execute(
            "edit",
            &json!({
                "path": "crlf.sh",
                "edits": [{"oldText": "line2", "newText": "LINE_TWO\nEXTRA"}]
            })
            .to_string(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(&crlf_path).unwrap(),
        "\u{feff}line1\r\nLINE_TWO\r\nEXTRA\r\nline3\r\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&crlf_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "edit must preserve original permissions");
    }
}

#[tokio::test]
async fn edit_detects_concurrent_external_modification() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let store = make_store(&ws, &dir.path().join("sessions"), false);

    fs::write(ws.join("shared.md"), "line one\nline two\n").unwrap();
    store
        .execute("read", r#"{"path":"shared.md"}"#, None)
        .await
        .unwrap();

    // External writer modifies the file.
    fs::write(ws.join("shared.md"), "line one\nline two\nexternal\n").unwrap();
    let err = store
        .execute(
            "edit",
            &json!({"path": "shared.md", "edits": [{"oldText": "line one", "newText": "LINE ONE"}]})
                .to_string(),
            None,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("changed since you read it"), "{err}");
}

// ===========================================================================
// 5. RUNTIME, MULTIMODAL, LEGACY COMPAT, AND DREAMING CANCELLATION
// ===========================================================================

#[tokio::test]
async fn awake_and_openai_receive_strictly_the_four_tools() {
    let fixture = Fixture::new();
    let seen_deepseek = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let ds_mock = {
        let seen = seen_deepseek.clone();
        MockServer::start(move |req| {
            let names: Vec<String> = body(req)["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
                .collect();
            *seen.lock().unwrap() = names;
            sse_text("ok")
        })
    }
    .await;
    let settings = fixture.settings(&ds_mock.url, "deepseek", "deepseek-chat");
    run_turn(&settings, "check-tools", "hi", false)
        .await
        .unwrap();
    assert_eq!(
        *seen_deepseek.lock().unwrap(),
        vec!["bash", "read", "write", "edit"]
    );

    let creds = fixture.path("creds");
    write_openai_credentials(&creds);
    let seen_openai = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let oa_mock = {
        let seen = seen_openai.clone();
        MockServer::start(move |req| {
            let names: Vec<String> = body(req)["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_owned())
                .collect();
            *seen.lock().unwrap() = names;
            Response::sse(&[
                &sse_data(&json!({"type":"response.output_text.delta","output_index":0,"delta":"ok"})),
                &sse_data(&json!({"type":"response.completed","response":{"status":"completed","output":[]}})),
            ])
        })
    }
    .await;
    let mut oa_settings = fixture.settings(&oa_mock.url, "openai", "gpt-5");
    oa_settings.credentials_dir = Some(creds);
    run_turn(&oa_settings, "check-tools-oa", "hi", false)
        .await
        .unwrap();
    assert_eq!(
        *seen_openai.lock().unwrap(),
        vec!["bash", "read", "write", "edit"]
    );
}

#[tokio::test]
async fn openai_multimodal_read_sends_input_image_and_keeps_session_history_compact() {
    let fixture = Fixture::new();
    let creds = fixture.path("creds");
    write_openai_credentials(&creds);
    let requests = Arc::new(AtomicUsize::new(0));
    let saw_image_part = Arc::new(AtomicUsize::new(0));
    let mock = {
        let requests = requests.clone();
        let saw_image_part = saw_image_part.clone();
        MockServer::start(move |req| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                let item = json!({
                    "type": "function_call",
                    "id": "fc_1",
                    "call_id": "call_img",
                    "name": "read",
                    "arguments": r#"{"path":"photo.png"}"#,
                    "status": "completed"
                });
                Response::sse(&[
                    &sse_data(&json!({"type":"response.output_item.done","output_index":0,"item":item})),
                    &sse_data(&json!({"type":"response.completed","response":{"status":"completed","output":[item]}})),
                ])
            } else {
                let b = body(req);
                let input = b["input"].as_array().unwrap();
                let fco = input
                    .iter()
                    .find(|i| i["type"] == "function_call_output" && i["call_id"] == "call_img")
                    .expect("function_call_output missing");
                let parts = fco["output"]
                    .as_array()
                    .expect("multimodal output must be an array");
                assert!(parts.iter().any(|p| p["type"] == "input_text"));
                let img = parts
                    .iter()
                    .find(|p| p["type"] == "input_image")
                    .expect("input_image missing");
                assert!(
                    img["image_url"]
                        .as_str()
                        .unwrap()
                        .starts_with("data:image/png;base64,")
                );
                saw_image_part.fetch_add(1, Ordering::SeqCst);
                Response::sse(&[
                    &sse_data(&json!({"type":"response.output_text.delta","output_index":0,"delta":"I see a colorful grid."})),
                    &sse_data(&json!({"type":"response.completed","response":{"status":"completed","output":[]}})),
                ])
            }
        })
    }
    .await;

    let mut settings = fixture.settings(&mock.url, "openai", "gpt-5");
    settings.credentials_dir = Some(creds);
    agent::prepare(&settings).unwrap();
    fs::write(fixture.workspace_file("photo.png"), make_png_bytes(64, 64)).unwrap();

    let reply = run_turn(&settings, "vision", "describe photo.png", false)
        .await
        .unwrap();
    assert_eq!(reply, "I see a colorful grid.");
    assert_eq!(saw_image_part.load(Ordering::SeqCst), 1);

    // Verify large base64 data was NOT persisted into the session JSONL or tool log.
    let session_jsonl = fs::read_to_string(fixture.path("state/sessions/vision.jsonl")).unwrap();
    assert!(session_jsonl.contains("omitted_from_history"));
    assert!(!session_jsonl.contains("iVBORw0KGgo"));
    let tools_jsonl =
        fs::read_to_string(fixture.path("state/sessions/vision.tools.jsonl")).unwrap();
    assert!(!tools_jsonl.contains("iVBORw0KGgo"));
}

#[tokio::test]
async fn deepseek_text_model_degrades_gracefully_on_image_read() {
    let fixture = Fixture::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = {
        let calls = calls.clone();
        MockServer::start(move |req| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                sse_tool("c1", "read", r#"{"path":"photo.png"}"#)
            } else {
                let res = last_tool_result(req);
                assert!(res.contains("does not support image inputs"), "{res}");
                assert!(
                    !req.body.contains("image_url"),
                    "must not send image_url to deepseek-chat"
                );
                sse_text("当前模型不支持查看图片")
            }
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    agent::prepare(&settings).unwrap();
    fs::write(fixture.workspace_file("photo.png"), make_png_bytes(16, 16)).unwrap();

    let reply = run_turn(&settings, "no-vision", "看图", false)
        .await
        .unwrap();
    assert_eq!(reply, "当前模型不支持查看图片");
}

#[tokio::test]
async fn legacy_v03_sessions_replay_without_reregistering_or_reexecuting_old_tools() {
    let fixture = Fixture::new();
    let saw_legacy_history = Arc::new(AtomicUsize::new(0));
    let mock = {
        let saw_legacy_history = saw_legacy_history.clone();
        MockServer::start(move |req| {
            let b = body(req);
            // Active tool definitions still contain strictly the 4 new tools.
            let tool_names: Vec<&str> = b["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap())
                .collect();
            assert_eq!(tool_names, vec!["bash", "read", "write", "edit"]);

            // Historical legacy tool calls & results are replayed cleanly.
            let msgs = b["messages"].as_array().unwrap();
            let has_old_list = msgs.iter().any(|m| {
                m["tool_calls"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|c| c["function"]["name"] == "list"))
            });
            let has_old_result = msgs.iter().any(|m| {
                m["role"] == "tool"
                    && m["content"]
                        .as_str()
                        .is_some_and(|s| s.contains("MEMORY.md  120 B"))
            });
            if has_old_list && has_old_result {
                saw_legacy_history.fetch_add(1, Ordering::SeqCst);
            }
            sse_text("老历史正常继续")
        })
    }
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    agent::prepare(&settings).unwrap();

    // Seed a v0.3.1 session containing removed `list`, `search`, `move`, `delete` calls.
    let s = session::Session::open(&settings.sessions, "legacy").unwrap();
    s.append(&[
        json!({"role":"user","content":"列出文件","_at":1_767_225_600_000u64}),
        json!({
            "role":"assistant",
            "content":null,
            "tool_calls":[
                {"id":"old_1","type":"function","function":{"name":"list","arguments":"{}"}},
                {"id":"old_2","type":"function","function":{"name":"search","arguments":"{\"query\":\"coffee\"}"}}
            ],
            "_provider":"deepseek",
            "_model":"deepseek-chat"
        }),
        json!({"role":"tool","tool_call_id":"old_1","content":"MEMORY.md  120 B","_provider":"deepseek","_model":"deepseek-chat"}),
        json!({"role":"tool","tool_call_id":"old_2","content":"no matches","_provider":"deepseek","_model":"deepseek-chat"}),
        json!({"role":"assistant","content":"已列出","_provider":"deepseek","_model":"deepseek-chat"}),
    ])
    .unwrap();
    drop(s);

    let reply = run_turn(&settings, "legacy", "继续聊", false)
        .await
        .unwrap();
    assert_eq!(reply, "老历史正常继续");
    assert_eq!(saw_legacy_history.load(Ordering::SeqCst), 1);

    // Dreaming can also read and render legacy session turns cleanly.
    let dream_report = dream::run_once(
        &settings,
        &Activity::new(),
        Trigger::Manual { force: false },
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        dream_report.status,
        Status::Completed,
        "{}",
        dream_report.reason
    );
}

#[cfg(unix)]
#[tokio::test]
async fn dreaming_cancellation_kills_in_flight_bash_process_group() {
    let fixture = Fixture::new();
    let pid_file = fixture.workspace_file("dream-child.pid");
    let pid_file_str = pid_file.display().to_string();
    let mock = MockServer::start(move |_| {
        let cmd = format!("sleep 60 & echo $! > '{pid_file_str}'; wait");
        sse_tool(
            "d_bash",
            "bash",
            &json!({"command": cmd, "timeout": 30}).to_string(),
        )
    })
    .await;
    let settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    agent::prepare(&settings).unwrap();
    let record = session::Session::open(&settings.sessions, "chat").unwrap();
    record
        .append(&[json!({"role":"user","content":"需要整理的经历"})])
        .unwrap();
    drop(record);

    let activity = Activity::new();
    let run_handle = {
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
            .unwrap()
        })
    };

    // Wait until the grandchild PID file appears, then simulate incoming user message.
    let mut child_pid = None;
    for _ in 0..100 {
        if let Ok(text) = fs::read_to_string(&pid_file)
            && let Ok(pid) = text.trim().parse::<i32>()
        {
            child_pid = Some(pid);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let child_pid = child_pid.expect("dreaming bash child never started");
    activity.poke();

    let report = tokio::time::timeout(Duration::from_secs(3), run_handle)
        .await
        .expect("dreaming must cancel promptly")
        .unwrap();
    assert_eq!(report.status, Status::Cancelled, "{}", report.reason);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !pid_alive(child_pid),
        "dreaming bash grandchild {child_pid} was leaked after cancellation"
    );
    let checkpoint = dream::load(&settings.home).unwrap();
    assert_eq!(checkpoint.last_status, "cancelled");
    assert!(checkpoint.positions.is_empty());
}

// ===========================================================================
// 7. FINAL REVIEW REGRESSION TESTS (v0.3.1 UPGRADE, PERMISSIONS, EDGE CASES)
// ===========================================================================

#[tokio::test]
async fn v031_workspace_upgrade_preserves_user_docs_and_overrides_legacy_tool_hints() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let sessions = ws.join("sessions");
    fs::create_dir_all(&ws).unwrap();

    // Simulate an existing v0.3.1 workspace with old 7-tool AGENTS.md & DREAM.md
    // and user-customized SOUL.md / MEMORY.md.
    let v031_agents = "# AGENTS.md\nworkspace 里的所有东西都是文档。能用的只有七个原语：`list`、`read`、`search`、`write`、`edit`、`move`、`delete`。\n- 路径相对于 workspace 根目录，不要用绝对路径。\n";
    let v031_dream =
        "# DREAM.md\n- 用 `search` 找出相关的既有文档\n- `list` 看看 workspace 现在长什么样\n";
    let custom_soul = "# SOUL.md\n我的自定义人格，绝不能被升级覆盖。\n";
    let custom_memory = "# MEMORY.md\n- 用户喜欢手冲耶加雪菲。\n";

    fs::write(ws.join("AGENTS.md"), v031_agents).unwrap();
    fs::write(ws.join("DREAM.md"), v031_dream).unwrap();
    fs::write(ws.join("SOUL.md"), custom_soul).unwrap();
    fs::write(ws.join("MEMORY.md"), custom_memory).unwrap();

    // Initialization must be idempotent and never overwrite existing docs.
    let created = nico_agents::workspace::init(&ws, &sessions).unwrap();
    assert!(created.created.contains(&"USER.md".to_owned()));
    assert!(!created.created.contains(&"AGENTS.md".to_owned()));
    assert_eq!(
        fs::read_to_string(ws.join("AGENTS.md")).unwrap(),
        v031_agents
    );
    assert_eq!(fs::read_to_string(ws.join("DREAM.md")).unwrap(), v031_dream);
    assert_eq!(fs::read_to_string(ws.join("SOUL.md")).unwrap(), custom_soul);
    assert_eq!(
        fs::read_to_string(ws.join("MEMORY.md")).unwrap(),
        custom_memory
    );

    // Doctor/upgrade detector flags legacy tool references non-destructively.
    let legacy = nico_agents::workspace::legacy_tool_references(&ws);
    assert_eq!(legacy, vec!["AGENTS.md".to_owned(), "DREAM.md".to_owned()]);

    // System prompt keeps user customizations AND authoritatively overrides legacy tools.
    let awake = nico_agents::workspace::build_system_prompt(
        &ws,
        agent::Mode::Awake,
        &nico_agents::config::ContextConfig::default(),
    )
    .unwrap();
    assert!(awake.system.contains("Everything is Doc."));
    assert!(
        awake
            .system
            .contains("Use only the tools exposed by this runtime")
    );
    assert!(
        awake
            .system
            .contains("ignore those outdated tool instructions")
    );
    assert!(awake.system.contains("我的自定义人格，绝不能被升级覆盖"));
    assert!(awake.system.contains("手冲耶加雪菲"));

    // Fresh v0.4.0 workspace has no legacy tool references.
    let fresh = tempfile::tempdir().unwrap();
    nico_agents::workspace::init(fresh.path(), &fresh.path().join("sessions")).unwrap();
    assert!(nico_agents::workspace::legacy_tool_references(fresh.path()).is_empty());
}

#[tokio::test]
async fn legacy_allow_write_false_refuses_silent_bash_escalation() {
    let fixture = Fixture::new();
    let mock = MockServer::start(|_| sse_text("should never be called")).await;
    let mut settings = fixture.settings(&mock.url, "deepseek", "deepseek-chat");
    settings.allow_write = false;

    // Agent loop must fail closed before making any model call.
    let err = run_turn(&settings, "s1", "hello", false).await.unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("allow_write = false"), "{msg}");
    assert!(msg.contains("bash"), "{msg}");
    assert!(msg.contains("nico config set allow_write true"), "{msg}");

    // Defense in depth: Store::execute refuses bash, write, and edit when allow_write = false.
    let store = Store::open(
        &settings.workspace,
        &settings.sessions,
        Policy {
            allow_write: false,
            supports_vision: false,
            model_label: "test/model".to_owned(),
        },
    )
    .unwrap();
    let bash_err = store
        .execute("bash", &json!({"command": "echo hi"}).to_string(), None)
        .await
        .unwrap_err();
    assert!(bash_err.to_string().contains("allow_write = false"));
    let write_err = store
        .execute(
            "write",
            &json!({"path": "a.txt", "content": "x"}).to_string(),
            None,
        )
        .await
        .unwrap_err();
    assert!(write_err.to_string().contains("allow_write = false"));
}

#[tokio::test]
async fn ilink_rejects_empty_owner_and_quarantines_mismatched_pending_owner() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        nico_agents::ilink::Endpoint::new(
            "https://example.com",
            "tok",
            "",
            dir.path().to_path_buf()
        )
        .is_err()
    );
    assert!(
        nico_agents::ilink::Endpoint::new(
            "https://example.com",
            "",
            "owner-a",
            dir.path().to_path_buf()
        )
        .is_err()
    );

    // Simulate a pending message from owner-a left in state after re-binding to owner-b.
    let ep = nico_agents::ilink::Endpoint::new(
        "https://example.com",
        "tok",
        "owner-b",
        dir.path().to_path_buf(),
    )
    .unwrap();
    let mut state = json!({
        "cursor": "",
        "seen": [],
        "pending": {
            "id": "msg-from-old-owner",
            "user": "owner-a",
            "context": "ctx",
            "text": "run bash rm -rf",
            "session": "wechat-old",
            "phase": "received"
        }
    });
    let invoked = Arc::new(AtomicUsize::new(0));
    let invoked_ref = invoked.clone();
    nico_agents::ilink::process_pending(&ep, &mut state, &move |_, _| {
        let invoked_ref = invoked_ref.clone();
        async move {
            invoked_ref.fetch_add(1, Ordering::SeqCst);
            Ok("never".to_owned())
        }
    })
    .await
    .unwrap();
    assert_eq!(
        invoked.load(Ordering::SeqCst),
        0,
        "mismatched owner must never execute"
    );
    assert!(
        state["pending"].is_null(),
        "mismatched pending must be quarantined"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn bash_handles_background_pipe_holders_gracefully_and_enforces_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let store = make_store(&ws, &dir.path().join("sessions"), false);

    // 1. Silent background child holding inherited stdout open must return after
    //    ~100ms idle grace instead of waiting for the 10s timeout.
    let started = std::time::Instant::now();
    let silent = store
        .execute(
            "bash",
            &json!({"command": "echo done; (sleep 5) &", "timeout": 10}).to_string(),
            None,
        )
        .await
        .unwrap();
    assert!(!silent.is_error, "{}", silent.text);
    assert!(silent.text.contains("done"), "{}", silent.text);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "silent background pipe holder hung bash for {:?}",
        started.elapsed()
    );

    // 2. Actively writing background child holding inherited stdout open after
    //    shell exit must still respect `timeout` instead of hanging forever.
    //    Use a pure built-in loop (zero external `seq`/`sleep` fork latency on
    //    loaded macOS runners) so output stays continuous past `EXIT_STDIO_GRACE_MS`;
    //    closing the read end on timeout sends SIGPIPE and exits the loop cleanly.
    let started = std::time::Instant::now();
    let noisy = store
        .execute(
            "bash",
            &json!({
                "command": "(while :; do printf 'tick\\n'; done) &",
                "timeout": 0.4
            })
            .to_string(),
            None,
        )
        .await
        .unwrap();
    assert!(noisy.is_error, "{}", noisy.text);
    assert!(
        noisy.text.contains("Command timed out")
            && noisy.text.contains("background processes kept writing"),
        "{}",
        noisy.text
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "noisy background pipe holder ignored timeout: {:?}",
        started.elapsed()
    );
    // Remove only this test's spilled log (never call global cleanup_temp_files()
    // in a parallel test binary, as concurrent tests may be reading their own logs).
    if let Some((_, tail)) = noisy
        .text
        .split_once("saved): ")
        .or_else(|| noisy.text.split_once("Full output: "))
        && let Some(path) = tail.split(']').next()
    {
        let _ = fs::remove_file(path.trim());
    }
}

#[tokio::test]
async fn read_handles_edge_cases_blank_lines_utf8_chunks_single_long_line_and_special_files() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let store = make_store(&ws, &dir.path().join("sessions"), true);

    // 1. Trailing blank lines and single newline must NOT trigger false truncation.
    fs::write(ws.join("blank.txt"), "a\n\n").unwrap();
    let blank = store
        .execute("read", &json!({"path": "blank.txt"}).to_string(), None)
        .await
        .unwrap();
    assert_eq!(blank.text, "a\n");

    fs::write(ws.join("only_nl.txt"), "\n").unwrap();
    let only_nl = store
        .execute("read", &json!({"path": "only_nl.txt"}).to_string(), None)
        .await
        .unwrap();
    assert_eq!(only_nl.text, "");

    // 2. Multi-byte UTF-8 spanning the 8 KiB streaming chunk boundary.
    let mut big_utf8 = "a".repeat(8191);
    big_utf8.push_str("你好世界\n第二行\n");
    fs::write(ws.join("chunk_utf8.txt"), &big_utf8).unwrap();
    let utf8_res = store
        .execute("read", &json!({"path": "chunk_utf8.txt"}).to_string(), None)
        .await
        .unwrap();
    assert!(utf8_res.text.contains("你好世界\n第二行"));

    // 3. Single ultra-long line (> 64 KiB, no newlines) returns bounded hint without OOM.
    fs::write(ws.join("longline.txt"), "z".repeat(80 * 1024)).unwrap();
    let long_res = store
        .execute("read", &json!({"path": "longline.txt"}).to_string(), None)
        .await
        .unwrap();
    assert!(
        long_res.text.contains("exceeds 32.0KB limit"),
        "{}",
        long_res.text
    );
    assert!(long_res.text.contains("80.0KB"), "{}", long_res.text);

    // 4. Special files (device / FIFO) are rejected immediately without blocking.
    #[cfg(unix)]
    {
        let dev_err = store
            .execute("read", &json!({"path": "/dev/zero"}).to_string(), None)
            .await
            .unwrap_err();
        assert!(
            dev_err.to_string().contains("not a regular file"),
            "{dev_err}"
        );

        let fifo_path = ws.join("pipe.fifo");
        let c_path = std::ffi::CString::new(fifo_path.to_str().unwrap()).unwrap();
        // SAFETY: mkfifo with valid NUL-terminated path and mode 0600.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let fifo_err = store
            .execute("read", &json!({"path": "pipe.fifo"}).to_string(), None)
            .await
            .unwrap_err();
        assert!(
            fifo_err.to_string().contains("not a regular file"),
            "{fifo_err}"
        );
    }

    // 5. Corrupt PNG (valid header, corrupt body) fails cleanly.
    let mut corrupt = make_png_bytes(4, 4);
    corrupt.truncate(30);
    fs::write(ws.join("corrupt.png"), &corrupt).unwrap();
    let corrupt_err = store
        .execute("read", &json!({"path": "corrupt.png"}).to_string(), None)
        .await
        .unwrap_err();
    assert!(
        corrupt_err.to_string().contains("failed to decode"),
        "{corrupt_err}"
    );

    // 6. Decompression bomb (tiny file with a valid-CRC PNG IHDR declaring
    //    20000x20000 pixels) is rejected BEFORE decoding with zero OOM.
    let mut bomb = make_png_bytes(2, 2);
    bomb[16..20].copy_from_slice(&20_000u32.to_be_bytes());
    bomb[20..24].copy_from_slice(&20_000u32.to_be_bytes());
    // Recompute IEEE CRC-32 for IHDR type+data (bytes 12..29).
    let mut crc: u32 = 0xffff_ffff;
    for &byte in &bomb[12..29] {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    bomb[29..33].copy_from_slice(&(!crc).to_be_bytes());
    fs::write(ws.join("bomb.png"), &bomb).unwrap();
    let bomb_err = store
        .execute("read", &json!({"path": "bomb.png"}).to_string(), None)
        .await
        .unwrap_err();
    assert!(
        bomb_err.to_string().contains("safe decoding limit"),
        "{bomb_err}"
    );
}

#[tokio::test]
async fn unknown_future_model_falls_back_gracefully_when_provider_rejects_image() {
    let fixture = Fixture::new();
    let img_path = fixture.workspace_file("chart.png");
    fs::create_dir_all(img_path.parent().unwrap()).unwrap();
    fs::write(&img_path, make_png_bytes(16, 16)).unwrap();

    // Simulate a future unknown DeepSeek model whose endpoint rejects `image_url` with HTTP 400.
    let step = Arc::new(AtomicUsize::new(0));
    let step_ref = step.clone();
    let mock = MockServer::start(move |req| {
        let req_body = body(req);
        match step_ref.fetch_add(1, Ordering::SeqCst) {
            0 => sse_tool("call_img", "read", r#"{"path":"chart.png"}"#),
            1 => {
                // First attempt with unknown model includes image_url -> server rejects with 400.
                assert!(
                    req_body.to_string().contains("image_url"),
                    "expected image_url on first attempt: {req_body}"
                );
                Response::json(
                    400,
                    &json!({"error": {"message": "image_url is not supported"}}),
                )
            }
            2 => {
                // Automatic retry degrades image to text note without crashing the turn.
                assert!(
                    !req_body.to_string().contains("image_url"),
                    "retry must not contain image_url: {req_body}"
                );
                assert!(
                    last_tool_result(req).contains("rejected image input"),
                    "{req_body}"
                );
                sse_text("已自动降级为纯文本处理")
            }
            _ => panic!("unexpected extra request"),
        }
    })
    .await;

    let settings = fixture.settings(&mock.url, "deepseek", "deepseek-future-v5");
    let reply = run_turn(&settings, "future", "看看 chart.png", false)
        .await
        .unwrap();
    assert_eq!(reply, "已自动降级为纯文本处理");
    assert_eq!(step.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn unknown_future_openai_model_falls_back_gracefully_when_provider_rejects_image() {
    let fixture = Fixture::new();
    let creds = fixture.path("creds");
    write_openai_credentials(&creds);
    let img_path = fixture.workspace_file("photo.png");
    fs::create_dir_all(img_path.parent().unwrap()).unwrap();
    fs::write(&img_path, make_png_bytes(16, 16)).unwrap();

    let step = Arc::new(AtomicUsize::new(0));
    let step_ref = step.clone();
    let mock = MockServer::start(move |req| {
        let req_body = body(req);
        match step_ref.fetch_add(1, Ordering::SeqCst) {
            0 => {
                let item = json!({
                    "type": "function_call",
                    "id": "fc_1",
                    "call_id": "fc_img",
                    "name": "read",
                    "arguments": "{\"path\":\"photo.png\"}",
                    "status": "completed"
                });
                Response::sse(&[
                    &sse_data(&json!({
                        "type": "response.output_item.done",
                        "output_index": 0,
                        "item": item
                    })),
                    &sse_data(&json!({
                        "type": "response.completed",
                        "response": {
                            "status": "completed",
                            "output": [item]
                        }
                    })),
                ])
            }
            1 => {
                assert!(req_body.to_string().contains("input_image"));
                Response::json(
                    400,
                    &json!({"error": {"code": "invalid_type", "message": "input_image not supported"}}),
                )
            }
            2 => {
                assert!(!req_body.to_string().contains("input_image"));
                assert!(req_body.to_string().contains("rejected image input"));
                Response::sse(&[
                    &sse_data(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "OpenAI 自动降级成功"})),
                    &sse_data(&json!({"type": "response.completed", "response": {"status": "completed", "output": []}})),
                ])
            }
            _ => panic!("unexpected extra request"),
        }
    })
    .await;

    let mut settings = fixture.settings(&mock.url, "openai", "future-codex-text-only");
    settings.credentials_dir = Some(creds);
    let reply = run_turn(&settings, "future_oai", "看看 photo.png", false)
        .await
        .unwrap();
    assert_eq!(reply, "OpenAI 自动降级成功");
    assert_eq!(step.load(Ordering::SeqCst), 3);
}
