//! Command-line acceptance: workspace commands are idempotent and Dreaming
//! refuses to invent work.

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
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn config(&self) -> PathBuf {
        let path = self.path("config.toml");
        std::fs::write(
            &path,
            format!(
                "provider = \"deepseek\"\nmodel = \"test-model\"\ntimeout_secs = 5\nhome = {:?}\nworkspace = {:?}\nsessions = {:?}\n",
                self.path("state").to_string_lossy(),
                self.path("workspace").to_string_lossy(),
                self.path("state/sessions").to_string_lossy(),
            ),
        )
        .unwrap();
        path
    }
    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_nico-agents"))
            .args(args)
            .env("NICO_CONFIG", self.config())
            .env("XDG_DATA_HOME", self.path("data"))
            .env("HOME", self.dir.path())
            .env_remove("DEEPSEEK_API_KEY")
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }
}

fn workspace_documents() -> [&'static str; 6] {
    [
        "AGENTS.md",
        "SOUL.md",
        "USER.md",
        "MEMORY.md",
        "DREAM.md",
        "skills",
    ]
}

#[test]
fn workspace_init_is_idempotent_and_keeps_user_edits() {
    let cli = Cli::new();
    let (ok, stdout, stderr) = cli.run(&["workspace", "init"]);
    assert!(ok, "init failed: {stderr}");
    assert!(stdout.contains("Workspace already initialized") || stdout.contains("Created"));
    for name in workspace_documents() {
        assert!(cli.path("workspace").join(name).exists(), "{name} missing");
    }
    assert!(cli.path("state/sessions").is_dir());

    let soul = cli.path("workspace/SOUL.md");
    std::fs::write(&soul, "我的人格由我自己写").unwrap();
    let (ok, stdout, stderr) = cli.run(&["workspace", "init"]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("already initialized"), "{stdout}");
    assert_eq!(
        std::fs::read_to_string(&soul).unwrap(),
        "我的人格由我自己写"
    );
}

#[test]
fn workspace_status_reports_paths_context_budget_and_dreaming() {
    let cli = Cli::new();
    let (ok, stdout, stderr) = cli.run(&["workspace", "status"]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains(&cli.path("workspace").to_string_lossy().to_string()));
    assert!(stdout.contains("awake context"), "{stdout}");
    assert!(stdout.contains("dreaming context"), "{stdout}");
    assert!(stdout.contains("MEMORY.md"), "{stdout}");
    assert!(stdout.contains("last success never"), "{stdout}");
    assert!(stdout.contains("daily 04:00 local"), "{stdout}");
}

#[test]
fn dream_without_new_experience_is_skipped_without_a_model_call() {
    let cli = Cli::new();
    let started = std::time::Instant::now();
    let (ok, stdout, stderr) = cli.run(&["dream"]);
    assert!(
        ok,
        "dream must succeed when there is nothing to do: {stderr}"
    );
    assert!(stdout.contains("Dreaming skipped"), "{stdout}");
    assert!(stdout.contains("no new experience"), "{stdout}");
    assert!(started.elapsed() < Duration::from_secs(20));
    // No credential is required for the skip path, which proves no model call happened.
    assert!(
        !cli.path("data/nico-agents/credentials/deepseek.key")
            .exists()
    );
}

#[test]
fn legacy_docs_configuration_still_selects_the_workspace() {
    let cli = Cli::new();
    let config = cli.path("legacy.toml");
    std::fs::write(
        &config,
        format!(
            "provider = \"deepseek\"\nmodel = \"test-model\"\nhome = {:?}\ndocs = {:?}\n",
            cli.path("state").to_string_lossy(),
            cli.path("legacy-docs").to_string_lossy(),
        ),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_nico-agents"))
        .args(["workspace", "init"])
        .env("NICO_CONFIG", &config)
        .env("XDG_DATA_HOME", cli.path("data"))
        .env("HOME", cli.dir.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(cli.path("legacy-docs/AGENTS.md").is_file());
    assert!(Path::new(&cli.path("legacy-docs")).is_dir());
    // Sessions default into the workspace, so the archive is one directory.
    assert!(cli.path("legacy-docs/sessions").is_dir());
}
