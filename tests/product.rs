//! Product-level acceptance: the commands a user actually types.
//!
//! These tests run the real binary in an isolated home directory. They cover
//! the parts that must not regress: the help surface, the non-interactive
//! behaviour of `setup`, configuration editing, machine-readable `status` and
//! `doctor`, the systemd unit that would be installed, and an end-to-end
//! `update` against a mocked GitHub release.

mod support;

use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

struct Cli {
    dir: tempfile::TempDir,
}

impl Cli {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cli = Self { dir };
        std::fs::create_dir_all(cli.path("home")).unwrap();
        std::fs::create_dir_all(cli.path("data")).unwrap();
        std::fs::create_dir_all(cli.path("config")).unwrap();
        cli
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn config_path(&self) -> PathBuf {
        self.path("config/nico-agents/config.toml")
    }

    fn write_config(&self, text: &str) {
        std::fs::create_dir_all(self.config_path().parent().unwrap()).unwrap();
        std::fs::write(self.config_path(), text).unwrap();
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_nico-agents"));
        command
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env_remove("NICO_CONFIG")
            .env_remove("DEEPSEEK_API_KEY")
            .env_remove("NICO_PROVIDER")
            .env_remove("NICO_MODEL")
            .env("NO_COLOR", "1")
            .current_dir(self.dir.path());
        command
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let output = self.command().args(args).output().unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    /// A configuration pointing at this fixture's directories.
    fn configure(&self, extra: &str) {
        self.write_config(&format!(
            "# my own notes\nprovider = \"deepseek\"\nmodel = \"test-model\"\ntimeout_secs = 5\n\nhome = {:?}\nworkspace = {:?}\n{extra}\n",
            self.path("state").to_string_lossy(),
            self.path("workspace").to_string_lossy(),
        ));
    }
}

#[test]
fn help_version_and_unknown_commands() {
    let cli = Cli::new();
    let (code, stdout, _) = cli.run(&["--help"]);
    assert_eq!(code, 0);
    for command in [
        "setup",
        "status",
        "doctor",
        "config",
        "auth",
        "chat",
        "serve",
        "start",
        "stop",
        "restart",
        "logs",
        "service",
        "update",
        "uninstall",
        "dream",
    ] {
        assert!(stdout.contains(command), "help omits {command}");
    }
    assert!(stdout.contains("--no-color"));

    let (code, stdout, _) = cli.run(&["--version"]);
    assert_eq!(code, 0);
    assert_eq!(stdout.trim(), format!("nico {}", env!("CARGO_PKG_VERSION")));

    let (code, _, stderr) = cli.run(&["nonsense"]);
    assert_eq!(code, 2, "an unknown command is a usage error");
    assert!(stderr.contains("unknown command"), "{stderr}");

    // Per-command help is available and exits successfully.
    for command in [
        "setup",
        "status",
        "doctor",
        "config",
        "service",
        "update",
        "uninstall",
    ] {
        let (code, stdout, _) = cli.run(&[command, "--help"]);
        assert_eq!(code, 0, "{command} --help failed");
        assert!(stdout.contains("nico"), "{command} --help is empty");
    }
}

#[test]
fn setup_without_a_terminal_reports_and_exits_three() {
    let cli = Cli::new();
    let started = std::time::Instant::now();
    let (code, stdout, _) = cli.run(&["setup"]);
    assert_eq!(code, 3, "no TTY means `needs setup`, not a hang");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "setup must not wait for input"
    );
    assert!(stdout.contains("not a terminal"), "{stdout}");
    assert!(stdout.contains("nico setup"), "{stdout}");
    // Nothing was created behind the user's back.
    assert!(!cli.config_path().exists());
    assert!(!cli.path("workspace/AGENTS.md").exists());
}

#[test]
fn config_editing_preserves_the_file_and_rejects_bad_values() {
    let cli = Cli::new();
    cli.configure("[dream]\nenabled = true\n");

    let (code, stdout, stderr) = cli.run(&["config", "set", "dream.enabled", "false"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("dream.enabled"), "{stdout}");
    let text = std::fs::read_to_string(cli.config_path()).unwrap();
    assert!(
        text.contains("# my own notes"),
        "comments must survive: {text}"
    );
    assert!(text.contains("[dream]\nenabled = false"), "{text}");
    assert!(text.contains("model = \"test-model\""));

    let (code, stdout, _) = cli.run(&["config", "get", "dream.enabled"]);
    assert_eq!(code, 0);
    assert_eq!(stdout.trim(), "false");

    // Out-of-range values are refused and nothing is written.
    let before = std::fs::read_to_string(cli.config_path()).unwrap();
    let (code, _, stderr) = cli.run(&["config", "set", "dream.interval_secs", "5"]);
    assert_eq!(code, 1, "a value below the validated range must fail");
    assert!(stderr.contains("dream.interval_secs"), "{stderr}");
    assert_eq!(std::fs::read_to_string(cli.config_path()).unwrap(), before);

    let (code, _, stderr) = cli.run(&["config", "set", "provider", "claude"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("provider"), "{stderr}");

    let (code, _, stderr) = cli.run(&["config", "set", "nonsense.key", "1"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("unknown setting"), "{stderr}");

    let (code, stdout, _) = cli.run(&["config", "path"]);
    assert_eq!(code, 0);
    assert_eq!(Path::new(stdout.trim()), cli.config_path());

    let (code, stdout, _) = cli.run(&["config"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("test-model"), "{stdout}");
    assert!(stdout.contains("Workspace"), "{stdout}");
}

#[test]
fn status_and_doctor_are_usable_by_scripts() {
    let cli = Cli::new();
    cli.configure("");
    let (code, _, stderr) = cli.run(&["workspace", "init"]);
    assert_eq!(code, 0, "workspace init failed: {stderr}");

    let (code, stdout, stderr) = cli.run(&["status", "--json"]);
    assert!(
        code == 0 || code == 1 || code == 2,
        "status exit {code}: {stderr}"
    );
    let value: Value = serde_json::from_str(&stdout).expect("status --json must be JSON");
    assert_eq!(value["workspace_ready"], true);
    assert_eq!(value["provider"], "DeepSeek API");
    assert_eq!(value["model"], "test-model");
    // No credential is stored in this fixture: the state says so instead of
    // implying authentication.
    assert_eq!(value["credentials"], "missing");
    assert_eq!(value["channel"], "not-configured");
    assert_eq!(value["owner"], "not-bound");
    assert_eq!(value["dreaming"]["enabled"], true);
    // No colour escapes in machine-readable output.
    assert!(!stdout.contains('\u{1b}'));

    let (code, stdout, stderr) = cli.run(&["status"]);
    assert!(!stdout.contains('\u{1b}'), "NO_COLOR output must be plain");
    assert!(stdout.contains("STATUS"), "{stdout}");
    assert!(stdout.contains("Workspace"), "{stdout}");
    // A missing credential is reported as missing, never as authenticated.
    assert!(stdout.contains("Missing"), "{stdout}");
    assert!(stdout.contains("Not bound"), "{stdout}");
    let _ = (code, stderr);

    let (code, stdout, stderr) = cli.run(&["doctor", "--json"]);
    let value: Value = serde_json::from_str(&stdout).expect("doctor --json must be JSON");
    assert!(value["checks"].as_array().is_some_and(|c| !c.is_empty()));
    assert!(code == 0 || code == 1 || code == 2, "{stderr}");
    // The live request is skipped unless asked for.
    let live = value["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["check"] == "Live request")
        .expect("doctor reports the live request check");
    assert_eq!(live["level"], "info");
}

#[test]
fn legacy_workspace_and_chat_commands_still_work() {
    let cli = Cli::new();
    cli.configure("");
    let (code, stdout, stderr) = cli.run(&["workspace", "init"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("Created"), "{stdout}");
    for name in ["AGENTS.md", "SOUL.md", "USER.md", "MEMORY.md", "DREAM.md"] {
        assert!(cli.path("workspace").join(name).is_file(), "{name} missing");
    }
    let (code, stdout, _) = cli.run(&["workspace"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("awake context"), "{stdout}");
    assert!(stdout.contains("last success never"), "{stdout}");

    // `chat` without a message reads stdin, which is still the documented
    // non-interactive path.
    let mut child = cli
        .command()
        .args(["chat", "demo"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write as _;
        child.stdin.as_mut().unwrap().write_all(b"hello").unwrap();
    }
    let output = child.wait_with_output().unwrap();
    // No credential is configured, so the turn fails cleanly instead of hanging.
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DeepSeek"), "{stderr}");
}

#[test]
fn install_unit_writes_a_unit_only_it_may_remove() {
    // This test changes the process environment on purpose: `unit_path()` reads
    // XDG_CONFIG_HOME, and no other test in this binary does so.
    let cli = Cli::new();
    unsafe { std::env::set_var("XDG_CONFIG_HOME", cli.path("config")) };
    let installation = nico_agents::service::Installation {
        binary: cli.path("bin/nico"),
        config: cli.config_path(),
        home: cli.path("home"),
        environment: Vec::new(),
    };
    let path = nico_agents::service::install_unit(&installation).unwrap();
    assert_eq!(path, cli.path("config/systemd/user/nico.service"));
    assert!(nico_agents::service::unit_is_ours(&path));
    assert!(nico_agents::service::remove_unit().unwrap());
    assert!(!path.exists());

    // A unit someone else wrote is never removed.
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "[Unit]\nDescription=mine\n").unwrap();
    assert!(!nico_agents::service::unit_is_ours(&path));
    assert!(nico_agents::service::remove_unit().is_err());
    assert!(path.exists());
    unsafe { std::env::remove_var("XDG_CONFIG_HOME") };
}

#[tokio::test]
async fn update_replaces_a_managed_installation_and_keeps_a_backup() {
    use support::{MockServer, Response, tar_gz};

    // A fake installation: a copy of the real binary in a writable directory,
    // which is how an installer-managed `~/.local/bin/nico` looks to `update`.
    let cli = Cli::new();
    cli.configure("");
    let bin_dir = cli.path("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let installed = bin_dir.join(if cfg!(windows) { "nico.exe" } else { "nico" });
    std::fs::copy(env!(concat!("CARGO_BIN_EXE_nico-agents")), &installed).unwrap();

    // A "new release" whose binary is a stand-in that reports the new version.
    let target = nico_agents::update::target().unwrap_or("x86_64-unknown-linux-musl");
    let asset = nico_agents::update::asset_name(target);
    #[cfg(unix)]
    let fake_binary: &[u8] =
        b"#!/bin/sh\n[ \"$1\" = \"--version\" ] && echo \"nico 9.9.9\"\nexit 0\n";
    #[cfg(not(unix))]
    let fake_binary: &[u8] = b"not used on this platform";
    let archive = tar_gz(&[("nico", fake_binary), ("QUICKSTART.md", b"quickstart")]);
    let checksums = support::sha256sums(&asset, &archive);

    let archive_for_handler = archive.clone();
    let checksums_for_handler = checksums.clone();
    let asset_for_handler = asset.to_owned();
    let mock = MockServer::start(move |request| {
        let path = request.path.split('?').next().unwrap_or("").to_owned();
        let host = request
            .headers
            .get("host")
            .cloned()
            .unwrap_or_else(|| "127.0.0.1".to_owned());
        let asset_url = format!("http://{host}/download/{asset_for_handler}");
        let sums_url = format!("http://{host}/download/SHA256SUMS");
        let release = serde_json::json!({
            "tag_name": "v9.9.9",
            "prerelease": false,
            "assets": [
                {"name": asset_for_handler, "browser_download_url": asset_url, "size": archive_for_handler.len()},
                {"name": "SHA256SUMS", "browser_download_url": sums_url, "size": checksums_for_handler.len()}
            ]
        });
        match path.as_str() {
            "/api/releases/latest" => Response::json(200, &release),
            "/download/SHA256SUMS" => Response::text(200, "text/plain", &checksums_for_handler),
            _ if path.ends_with(asset_for_handler.as_str()) => {
                Response::body(200, "application/gzip", archive_for_handler.clone())
            }
            _ => Response::text(404, "text/plain", "not found"),
        }
    })
    .await;

    // The child blocks while the mock server answers, so it runs on its own
    // thread: the test's current-thread runtime also drives the mock server.
    let binary = installed.clone();
    let env = (
        cli.path("home"),
        cli.path("config"),
        cli.path("data"),
        cli.path("state"),
        format!("{}/api", mock.url),
        format!("{}/download", mock.url),
    );
    let output = tokio::task::spawn_blocking(move || {
        Command::new(&binary)
            .args(["update", "--yes"])
            .env("HOME", env.0)
            .env("XDG_CONFIG_HOME", env.1)
            .env("XDG_DATA_HOME", env.2)
            .env("XDG_STATE_HOME", env.3)
            .env("NICO_RELEASE_API", env.4)
            .env("NICO_RELEASE_DOWNLOAD", env.5)
            .env("NO_COLOR", "1")
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if nico_agents::update::supported() {
        assert!(output.status.success(), "update failed: {stdout}\n{stderr}");
        assert!(stdout.contains("Checksum verified"), "{stdout}");
        assert!(stdout.contains("Updated to v9.9.9"), "{stdout}");
        // The installed file is the new one and the old one is kept beside it.
        let text = std::fs::read_to_string(&installed).unwrap();
        assert!(text.contains("9.9.9"), "the new binary was not installed");
        let backup = installed.with_file_name(if cfg!(windows) {
            "nico.exe.prev"
        } else {
            "nico.prev"
        });
        assert!(backup.exists(), "the previous binary must be kept");
        assert!(
            std::fs::read(&backup).unwrap().len() > 1024,
            "the backup should be the real previous binary"
        );
        // The workspace was not touched.
        assert!(!cli.path("workspace").exists() || cli.path("workspace").is_dir());
    } else {
        // No published release for this platform: the command refuses and the
        // installation stays exactly as it was.
        assert!(!output.status.success());
        assert!(stderr.contains("no published release"), "{stderr}");
        assert!(!std::fs::read(&installed).unwrap().is_empty());
    }
}

#[tokio::test]
async fn update_refuses_a_tampered_archive() {
    use support::{MockServer, Response, tar_gz};

    let cli = Cli::new();
    cli.configure("");
    let bin_dir = cli.path("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let installed = bin_dir.join(if cfg!(windows) { "nico.exe" } else { "nico" });
    std::fs::copy(env!("CARGO_BIN_EXE_nico-agents"), &installed).unwrap();
    let original = std::fs::read(&installed).unwrap();

    let target = nico_agents::update::target().unwrap_or("x86_64-unknown-linux-musl");
    let asset = nico_agents::update::asset_name(target);
    let archive = tar_gz(&[("nico", b"tampered")]);
    // A manifest that does not match the archive.
    let checksums = format!("{}  {asset}\n", "0".repeat(64));
    let archive_for_handler = archive.clone();
    let checksums_for_handler = checksums.clone();
    let asset_for_handler = asset.clone();
    let mock = MockServer::start(move |request| {
        let path = request.path.split('?').next().unwrap_or("").to_owned();
        let host = request
            .headers
            .get("host")
            .cloned()
            .unwrap_or_else(|| "127.0.0.1".to_owned());
        let asset_url = format!("http://{host}/download/{asset_for_handler}");
        let sums_url = format!("http://{host}/download/SHA256SUMS");
        let release = serde_json::json!({
            "tag_name": "v9.9.9",
            "prerelease": false,
            "assets": [
                {"name": asset_for_handler, "browser_download_url": asset_url, "size": archive_for_handler.len()},
                {"name": "SHA256SUMS", "browser_download_url": sums_url, "size": checksums_for_handler.len()}
            ]
        });
        match path.as_str() {
            "/api/releases/latest" => Response::json(200, &release),
            "/download/SHA256SUMS" => Response::text(200, "text/plain", &checksums_for_handler),
            _ if path.ends_with(asset_for_handler.as_str()) => {
                Response::body(200, "application/gzip", archive_for_handler.clone())
            }
            _ => Response::text(404, "text/plain", "not found"),
        }
    })
    .await;

    let binary = installed.clone();
    let env = (
        cli.path("home"),
        cli.path("config"),
        cli.path("data"),
        cli.path("state"),
        format!("{}/api", mock.url),
        format!("{}/download", mock.url),
    );
    let output = tokio::task::spawn_blocking(move || {
        Command::new(&binary)
            .args(["update", "--yes"])
            .env("HOME", env.0)
            .env("XDG_CONFIG_HOME", env.1)
            .env("XDG_DATA_HOME", env.2)
            .env("XDG_STATE_HOME", env.3)
            .env("NICO_RELEASE_API", env.4)
            .env("NICO_RELEASE_DOWNLOAD", env.5)
            .env("NO_COLOR", "1")
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "a tampered archive must fail");
    if nico_agents::update::supported() {
        assert!(stdout.contains("checksum mismatch"), "{stdout}\n{stderr}");
    } else {
        // No published release for this platform: update refuses before download.
        assert!(stderr.contains("no published release"), "{stderr}");
    }
    assert_eq!(
        std::fs::read(&installed).unwrap(),
        original,
        "the installed binary must be untouched"
    );
}

#[test]
fn a_stored_key_is_reported_as_stored_not_authenticated() {
    let cli = Cli::new();
    cli.configure("");
    let credentials = cli.path("data/nico-agents/credentials");
    std::fs::create_dir_all(&credentials).unwrap();
    std::fs::write(credentials.join("deepseek.key"), "sk-test").unwrap();
    let (code, _, stderr) = cli.run(&["workspace", "init"]);
    assert_eq!(code, 0, "{stderr}");

    let (_, stdout, _) = cli.run(&["status", "--json"]);
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        value["credentials"], "stored",
        "possession is not proof: {stdout}"
    );

    let (_, stdout, _) = cli.run(&["status"]);
    assert!(stdout.contains("Stored · unverified"), "{stdout}");
    assert!(!stdout.contains("Authenticated"), "{stdout}");
}

#[test]
fn an_expired_openai_token_is_not_reported_as_authenticated() {
    let cli = Cli::new();
    cli.configure("");
    // Go through the supported editing path, which also validates the value.
    let (code, _, stderr) = cli.run(&["config", "set", "provider", "openai"]);
    assert_eq!(code, 0, "{stderr}");
    let credentials = cli.path("data/nico-agents/credentials");
    std::fs::create_dir_all(&credentials).unwrap();
    // A refresh token but no usable access token.
    std::fs::write(
        credentials.join("openai.json"),
        r#"{"access_token":"","refresh_token":"r","expires_at":0}"#,
    )
    .unwrap();
    let (code, stdout, stderr) = cli.run(&["status", "--json"]);
    let value: Value = serde_json::from_str(&stdout).unwrap_or_else(|_| panic!("{stdout}{stderr}"));
    assert_eq!(value["credentials"], "refresh-on-use", "{stdout}");
    let _ = code;
}

#[test]
fn uninstall_needs_confirmation_and_keeps_the_data_by_default() {
    let cli = Cli::new();
    cli.configure("");
    let (code, _, stderr) = cli.run(&["workspace", "init"]);
    assert_eq!(code, 0, "{stderr}");
    // stdin is not a terminal in this test, so the command must refuse rather
    // than delete anything unattended.
    let (code, stdout, stderr) = cli.run(&["uninstall"]);
    assert_eq!(code, 1, "uninstall without confirmation must not proceed");
    assert!(
        stderr.contains("needs confirmation") || stdout.contains("needs confirmation"),
        "{stdout}{stderr}"
    );
    assert!(cli.path("workspace/AGENTS.md").is_file());
    assert!(cli.config_path().is_file());
}

#[tokio::test]
async fn a_second_receiver_exits_with_the_duplicate_start_code() {
    use support::{MockServer, Response};

    // The receiver keeps a single-instance lock. A second start must exit with a
    // dedicated code (17) that the unit lists in `RestartPreventExitStatus=`,
    // otherwise systemd would restart a duplicate forever.
    let cli = Cli::new();
    cli.configure("");
    let credentials = cli.path("data/nico-agents/credentials");
    std::fs::create_dir_all(&credentials).unwrap();
    let mock = MockServer::start(|_| {
        Response::json(
            200,
            &serde_json::json!({"ret":0,"msgs":[],"get_updates_buf":""}),
        )
        .delayed(Duration::from_secs(30))
    })
    .await;
    std::fs::write(
        credentials.join("ilink.json"),
        serde_json::json!({
            "bot_token": "token",
            "baseurl": mock.url,
            "ilink_bot_id": "bot",
            "ilink_user_id": "owner",
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(credentials.join("deepseek.key"), "sk-test").unwrap();
    let (code, _, stderr) = cli.run(&["workspace", "init"]);
    assert_eq!(code, 0, "{stderr}");

    let first = cli
        .command()
        .arg("serve")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // Wait until the receiver is actually polling, i.e. it holds the lock.
    let mut ready = false;
    for _ in 0..200 {
        if mock.count("/ilink/bot/getupdates") >= 1 {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(ready, "the first receiver never polled");

    let second = tokio::task::spawn_blocking({
        let cli_dir = cli.dir.path().to_path_buf();
        let args_env = (
            cli_dir.join("home"),
            cli_dir.join("config"),
            cli_dir.join("data"),
            cli_dir.join("state"),
        );
        move || {
            Command::new(env!("CARGO_BIN_EXE_nico-agents"))
                .arg("serve")
                .env("HOME", args_env.0)
                .env("XDG_CONFIG_HOME", args_env.1)
                .env("XDG_DATA_HOME", args_env.2)
                .env("XDG_STATE_HOME", args_env.3)
                .env("NO_COLOR", "1")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    let mut first = first;
    let _ = first.kill();
    let _ = first.wait();

    assert_eq!(
        second.status.code(),
        Some(17),
        "a duplicate start must use the dedicated exit code: {} {}",
        String::from_utf8_lossy(&second.stdout),
        String::from_utf8_lossy(&second.stderr)
    );
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(
        stderr.contains("already running") || stderr.contains("not started"),
        "{stderr}"
    );
}

/// Keeps the helper honest: `uninstall --purge` must name the paths first.
#[test]
fn purge_targets_are_inside_the_users_own_directories() {
    for (label, path) in nico_agents::uninstall::purge_targets() {
        assert!(path.is_absolute(), "{label}: {}", path.display());
        assert!(
            !path.ends_with(".local") && !path.ends_with(".config"),
            "{label} points at a shared directory: {}",
            path.display()
        );
    }
}

#[allow(dead_code)]
fn exists(path: &Path) -> bool {
    path.exists()
}
