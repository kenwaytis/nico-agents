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
        self.command_at(Path::new(env!("CARGO_BIN_EXE_nico-agents")))
    }

    fn command_at(&self, binary: &Path) -> Command {
        let mut command = Command::new(binary);
        command
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env_remove("NICO_CONFIG")
            .env_remove("NICO_RELEASE_API")
            .env_remove("NICO_RELEASE_DOWNLOAD")
            .env_remove("NICO_LANG")
            .env_remove("DEEPSEEK_API_KEY")
            .env_remove("NICO_WEB_ENABLED")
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
fn release_configuration_is_independent_and_can_be_restored() {
    let cli = Cli::new();
    cli.write_config("# keep\nupdate = { download_url = 'https://old.example', extra = 42 }\nprovider = 'openai' # deliberately incomplete\n");
    let result = cli
        .command()
        .args([
            "config",
            "set",
            "update.download_url",
            "https://new.example/release///",
            "update.api_url",
            "https://api.example/repo/",
        ])
        .env("NICO_RELEASE_DOWNLOAD", "bad transient override")
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result);
    let after = std::fs::read_to_string(cli.config_path()).unwrap();
    assert!(after.contains("extra = 42") && after.contains("# deliberately incomplete"));
    assert_eq!(
        cli.run(&["config", "get", "update.download_url"]).1.trim(),
        "https://new.example/release"
    );
    assert_eq!(
        cli.run(&["config", "get", "update.api_url"]).1.trim(),
        "https://api.example/repo"
    );
    assert_eq!(
        cli.run(&[
            "config",
            "set",
            "update.download_url",
            "https://bad.example",
            "update.api_url",
            "https://user:secret@api.example"
        ])
        .0,
        1
    );
    assert_eq!(std::fs::read_to_string(cli.config_path()).unwrap(), after);
    assert_eq!(cli.run(&["config", "unset", "update.api_url"]).0, 0);
    assert_eq!(cli.run(&["config", "unset", "update.download_url"]).0, 0);
    assert_eq!(
        cli.run(&["config", "get", "update.api_url"]).1.trim(),
        "https://api.github.com/repos/kenwaytis/nico-agents"
    );
    assert_eq!(
        cli.run(&["config", "get", "update.download_url"]).1.trim(),
        "https://github.com/kenwaytis/nico-agents/releases/download"
    );
    assert!(
        std::fs::read_to_string(cli.config_path())
            .unwrap()
            .contains("extra = 42")
    );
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

#[cfg(unix)]
mod release_updates {
    use super::*;
    use nico_agents::update;
    use std::{
        process::Output,
        sync::atomic::{AtomicUsize, Ordering},
    };
    use support::{MockServer, Response, tar_gz};

    const TAG: &str = "v9.9.9";
    const NEXT: &[u8] = b"#!/bin/sh\n[ \"$1\" = \"--version\" ] && echo 'nico 9.9.9'\n";

    fn asset() -> String {
        update::asset_name(update::target().unwrap())
    }

    fn release(asset_url: &str, sums_url: &str) -> Value {
        serde_json::json!({"tag_name": TAG, "assets": [
            {"name": asset(), "browser_download_url": asset_url},
            {"name": "SHA256SUMS", "browser_download_url": sums_url}
        ]})
    }

    fn raw(text: &str) -> Response {
        Response::body(0, "", text.as_bytes().to_vec())
    }

    fn installed(cli: &Cli) -> PathBuf {
        let bin = cli.path("home/.local/bin/nico");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::copy(env!("CARGO_BIN_EXE_nico-agents"), &bin).unwrap();
        bin
    }

    async fn run(mut command: Command) -> Output {
        command.env("NO_PROXY", "127.0.0.1,localhost");
        tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap()
    }

    fn assert_updated(result: Output, bin: &Path, visible: &str) {
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success(),
            "{stdout}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(stdout.contains(visible), "{stdout}");
        assert!(stdout.contains("Checksum verified"), "{stdout}");
        assert!(stdout.contains("Updated to v9.9.9"), "{stdout}");
        assert_eq!(std::fs::read(bin).unwrap(), NEXT);
        assert_eq!(
            std::fs::read(bin.with_extension("prev")).unwrap(),
            std::fs::read(env!("CARGO_BIN_EXE_nico-agents")).unwrap()
        );
    }

    #[tokio::test]
    async fn custom_api_keeps_the_default_api_supplied_download_behavior() {
        if !update::supported() {
            return;
        }
        let cli = Cli::new();
        cli.configure(""); // pre-v0.4.3 configuration with no [update]
        let bin = installed(&cli);
        let archive = tar_gz(&[("nico", NEXT)]);
        let sums = support::sha256sums(&asset(), &archive);
        let origin = MockServer::start(move |req| match req.path.as_str() {
            "/release-file" => Response::body(200, "application/gzip", archive.clone()),
            "/checksum-file" => Response::text(200, "text/plain", &sums),
            _ => Response::text(404, "text/plain", "unexpected"),
        })
        .await;
        let info = release(
            &format!("{}/release-file", origin.url),
            &format!("{}/checksum-file", origin.url),
        );
        let api = MockServer::start(move |req| match req.path.as_str() {
            "/repo/releases/latest" => Response::json(200, &info),
            _ => Response::text(404, "text/plain", "unexpected"),
        })
        .await;
        let mut command = cli.command_at(&bin);
        command
            .args(["update", "--yes"])
            .env("NICO_RELEASE_API", format!("{}/repo///", api.url));
        assert_updated(run(command).await, &bin, "/checksum-file");
        assert_eq!(api.count("/repo/releases/latest"), 1);
        assert_eq!(origin.count("/checksum-file"), 1);
        assert_eq!(origin.count("/release-file"), 1);
    }

    #[tokio::test]
    async fn mirror_and_api_precedence_drive_both_downloads_and_do_not_persist() {
        if !update::supported() {
            return;
        }
        let cli = Cli::new();
        let bin = installed(&cli);
        let archive = tar_gz(&[("nico", NEXT)]);
        let sums = support::sha256sums(&asset(), &archive);
        let info = release(
            "https://github.com/kenwaytis/nico-agents/releases/download/v9.9.9/official.tar.gz",
            "https://github.com/kenwaytis/nico-agents/releases/download/v9.9.9/SHA256SUMS",
        );
        let mirror = MockServer::start(move |req| {
            let path = req.path.as_str();
            let prefix = "/proxy/https://github.com/kenwaytis/nico-agents/releases/download";
            match path {
                "/repo/releases/latest" | "/cli/repo/releases/tags/v9.9.9" => Response::json(200, &info),
                "/redirected-sums" => Response::text(200, "text/plain", &sums),
                _ if path == format!("{prefix}/{TAG}/SHA256SUMS") => raw("HTTP/1.1 302 Found\r\nLocation: /redirected-sums\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                _ if path == format!("{prefix}/{TAG}/{}", asset()) => Response::body(200, "application/gzip", archive.clone()),
                _ => Response::text(404, "text/plain", "unexpected"),
            }
        }).await;
        let base = format!(
            "{}/proxy/https://github.com/kenwaytis/nico-agents/releases/download",
            mirror.url
        );
        let repo = format!("{}/repo", mirror.url);
        let wrong = format!("{}/must-not-be-requested", mirror.url);
        for mode in ["persisted", "env", "flag", "mirror"] {
            mirror.clear();
            let config_api = if mode == "mirror" { &wrong } else { &repo };
            let config_download = if mode == "persisted" { &base } else { &wrong };
            cli.configure(&format!("[update] # keep this table\napi_url = {config_api:?}\ndownload_url = {config_download:?}\n"));
            let before = std::fs::read(cli.config_path()).unwrap();
            std::fs::copy(env!("CARGO_BIN_EXE_nico-agents"), &bin).unwrap();
            let mut command = cli.command_at(&bin);
            command.args(["update", "--yes"]);
            match mode {
                "persisted" => {}
                "env" => {
                    command.env("NICO_RELEASE_DOWNLOAD", format!("{base}///"));
                }
                "flag" => {
                    command
                        .env("NICO_RELEASE_DOWNLOAD", &wrong)
                        .args(["--download-url", &base]);
                }
                "mirror" => {
                    command
                        .env("NICO_RELEASE_API", &wrong)
                        .env("NICO_RELEASE_DOWNLOAD", &wrong)
                        .args([
                            "--api-url",
                            &format!("{}/cli/repo/", mirror.url),
                            "--mirror",
                            &format!("{}/proxy///", mirror.url),
                            "--version",
                            "9.9.9",
                        ]);
                }
                _ => unreachable!(),
            }
            assert_updated(run(command).await, &bin, &base);
            let paths = mirror
                .requests()
                .into_iter()
                .map(|req| req.path)
                .collect::<Vec<_>>();
            let api_path = if mode == "mirror" {
                "/cli/repo/releases/tags/v9.9.9"
            } else {
                "/repo/releases/latest"
            };
            let prefix = "/proxy/https://github.com/kenwaytis/nico-agents/releases/download";
            assert_eq!(
                paths,
                [
                    api_path.to_owned(),
                    format!("{prefix}/{TAG}/SHA256SUMS"),
                    "/redirected-sums".into(),
                    format!("{prefix}/{TAG}/{}", asset())
                ],
                "{mode}"
            );
            assert_eq!(std::fs::read(cli.config_path()).unwrap(), before);
        }
    }

    #[tokio::test]
    async fn failed_downloads_preserve_the_binary_and_retry_only_transient_errors() {
        if !update::supported() {
            return;
        }
        let cli = Cli::new();
        let bin = installed(&cli);
        let archive = tar_gz(&[("nico", NEXT)]);
        let sums = support::sha256sums(&asset(), &archive);
        let tries = AtomicUsize::new(0);
        let server = MockServer::start(move |req| {
            let path = req.path.as_str();
            if path == "/repo/releases/latest" {
                // When mirrored, even missing download URLs are not needed.
                return Response::json(200, &serde_json::json!({"tag_name": TAG, "assets": [{"name": "SHA256SUMS"}, {"name": asset()}]}));
            }
            if path.starts_with("/missing/") {
                return Response::text(404, "text/plain", "gone");
            }
            if path.starts_with("/busy/") || (path.starts_with("/retry/") && tries.fetch_add(1, Ordering::Relaxed) < 2) {
                return Response::text(503, "text/plain", "try later");
            }
            if path.ends_with("/SHA256SUMS") {
                let body = if path.starts_with("/corrupt/") { format!("{}  {}\n", "0".repeat(64), asset()) } else { sums.clone() };
                return Response::text(200, "text/plain", &body);
            }
            if path.starts_with("/interrupt/") {
                return raw("HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nshort");
            }
            Response::body(200, "application/gzip", archive.clone())
        }).await;
        let blocked = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let refused = format!("http://{}", blocked.local_addr().unwrap());
        drop(blocked);
        let api = format!("{}/repo", server.url);
        let original = std::fs::read(&bin).unwrap();
        for (mode, message, sums_count, asset_count) in [
            ("missing", "HTTP 404", 1, 0),
            ("busy", "HTTP 503", 3, 0),
            ("interrupt", "interrupted or incomplete", 1, 3),
            ("corrupt", "checksum mismatch", 1, 1),
            ("refused", "cannot connect", 0, 0),
        ] {
            let base = if mode == "refused" {
                refused.clone()
            } else {
                format!("{}/{mode}", server.url)
            };
            let mut command = cli.command_at(&bin);
            command.args([
                "update",
                "--yes",
                "--api-url",
                &api,
                "--download-url",
                &base,
            ]);
            let result = run(command).await;
            let stdout = String::from_utf8_lossy(&result.stdout);
            assert_eq!(result.status.code(), Some(1), "{stdout}");
            assert!(
                stdout.contains(message) && stdout.contains("not touched"),
                "{stdout}"
            );
            assert_eq!(
                server.count(&format!("/{mode}/{TAG}/SHA256SUMS")),
                sums_count
            );
            assert_eq!(
                server.count(&format!("/{mode}/{TAG}/{}", asset())),
                asset_count
            );
            assert_eq!(std::fs::read(&bin).unwrap(), original);
            assert_eq!(std::fs::read_dir(bin.parent().unwrap()).unwrap().count(), 1);
        }
        let base = format!("{}/retry", server.url);
        for (args, code) in [(&["update", "--check"][..], 0), (&["update"][..], 1)] {
            let mut command = cli.command_at(&bin);
            command
                .args(args)
                .args(["--api-url", &api, "--download-url", &base]);
            let result = run(command).await;
            assert_eq!(result.status.code(), Some(code));
            if code != 0 {
                assert!(String::from_utf8_lossy(&result.stderr).contains("--yes"));
            }
            assert_eq!(server.count(&format!("/retry/{TAG}/SHA256SUMS")), 0);
        }
        let mut command = cli.command_at(&bin);
        command.args([
            "update",
            "--yes",
            "--api-url",
            &api,
            "--download-url",
            &base,
        ]);
        assert_updated(run(command).await, &bin, &base);
        assert_eq!(server.count(&format!("/retry/{TAG}/SHA256SUMS")), 3);
    }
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

#[test]
fn web_config_status_and_offline_doctor_reuse_deepseek_credentials() {
    let cli = Cli::new();
    cli.configure("");
    assert_eq!(cli.run(&["config", "get", "web.enabled"]).1.trim(), "true");
    assert_eq!(
        cli.run(&["config", "get", "web.provider"]).1.trim(),
        "deepseek"
    );
    assert_ne!(cli.run(&["config", "set", "web.provider", "openai"]).0, 0);
    assert_eq!(cli.run(&["config", "set", "provider", "openai"]).0, 0);
    let state = |key: Option<&str>| {
        let mut cmd = cli.command();
        if let Some(key) = key {
            cmd.env("DEEPSEEK_API_KEY", key);
        }
        let out = cmd.args(["status", "--json"]).output().unwrap();
        assert!(!String::from_utf8_lossy(&out.stdout).contains("nico-web-only-test-key"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("nico-web-only-test-key"));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["web"].clone()
    };
    let key = "nico-web-only-test-key";
    assert_eq!(state(None)["state"], "missing-credential");
    assert_eq!(
        state(Some("bad token\nvalue"))["state"],
        "missing-credential"
    );
    assert_eq!(state(Some(key))["state"], "configured");
    let cred = cli.path("data/nico-agents/credentials");
    std::fs::create_dir_all(&cred).unwrap();
    nico_agents::auth::write_private(&cred, "deepseek.key", key.as_bytes()).unwrap();
    assert_eq!(state(None)["state"], "configured");
    for (lang, label) in [
        ("en", "Web Tools"),
        ("zh-CN", "联网工具"),
        ("zh-TW", "網路工具"),
        ("ja", "ウェブツール"),
    ] {
        let (_, doctor, _) = cli.run(&["--lang", lang, "doctor"]);
        assert!(doctor.contains(label));
        assert!(!doctor.contains(key));
        assert!(cli.run(&["--lang", lang, "status"]).1.contains(label));
    }
    let (_, report, _) = cli.run(&["doctor", "--json"]);
    let report: Value = serde_json::from_str(&report).unwrap();
    let web = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["check"] == "Web Tools")
        .unwrap();
    assert_eq!(web["level"], "info");
    assert_eq!(web["detail"], "DeepSeek API · configured, key unverified");
    assert_eq!(cli.run(&["config", "set", "web.enabled", "false"]).0, 0);
    assert_eq!(state(Some(key))["state"], "disabled");
    assert_eq!(cli.run(&["config", "set", "web.enabled", "true"]).0, 0);
    assert_eq!(state(None)["state"], "configured");
    assert!(
        !std::fs::read_to_string(cli.config_path())
            .unwrap()
            .contains(key)
    );
}
