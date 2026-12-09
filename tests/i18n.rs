//! Internationalization & localization acceptance tests against the built binary.

use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Command,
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

    fn configure(&self, extra: &str) {
        self.write_config(&format!(
            "# my custom note\nprovider = \"deepseek\"\nmodel = \"test-model\"\ntimeout_secs = 5\n\nhome = {:?}\nworkspace = {:?}\n{extra}\n",
            self.path("state").to_string_lossy(),
            self.path("workspace").to_string_lossy(),
        ));
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_nico-agents"));
        command
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env_remove("NICO_CONFIG")
            .env_remove("NICO_LANG")
            .env_remove("NICO_INSTALLER_LANG")
            .env_remove("DEEPSEEK_API_KEY")
            .env_remove("NICO_PROVIDER")
            .env_remove("NICO_MODEL")
            .env("NO_COLOR", "1")
            .current_dir(self.dir.path());
        command
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        self.run_with_env(args, &[])
    }

    fn run_with_env(&self, args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
        let mut command = self.command();
        for &(k, v) in envs {
            command.env(k, v);
        }
        let output = command.args(args).output().unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }
}

fn char_width(ch: char) -> usize {
    if ch == '\u{200d}' || ('\u{fe00}'..='\u{fe0f}').contains(&ch) {
        return 0;
    }
    let cp = ch as u32;
    if matches!(
        cp,
        0x1100..=0x115f
            | 0x2e80..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe10..=0xfe19
            | 0xfe30..=0xfe6f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x1f300..=0x1faf8
            | 0x20000..=0x3fffd
    ) {
        2
    } else {
        1
    }
}

fn display_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

fn assert_no_leaked_keys_or_placeholders(output: &str, context: &str) {
    for line in output.lines() {
        assert!(
            !line.contains("installer.")
                && !line.contains("status.card.")
                && !line.contains("doctor.summary.")
                && !line.contains("setup.step"),
            "leaked raw message key in {context}: {line}"
        );
    }
    // Check common placeholder names do not appear un-interpolated.
    for token in [
        "{path}",
        "{error}",
        "{lang}",
        "{code}",
        "{version}",
        "{provider}",
        "{model}",
        "{value}",
    ] {
        assert!(
            !output.contains(token),
            "uninterpolated placeholder `{token}` in {context}: {output}"
        );
    }
}

#[test]
fn os_locale_does_not_auto_select_language_and_default_is_english() {
    let cli = Cli::new();
    let (code, stdout, _) = cli.run_with_env(
        &["--help"],
        &[("LC_ALL", "zh_CN.UTF-8"), ("LANG", "ja_JP.UTF-8")],
    );
    assert_eq!(code, 0);
    assert!(stdout.contains("Usage:"));
    assert!(!stdout.contains("用法："));
    assert!(!stdout.contains("使い方:"));

    let (code, get_out, _) = cli.run_with_env(
        &["config", "get", "language"],
        &[("LC_ALL", "ja_JP.UTF-8"), ("LANG", "zh_TW.UTF-8")],
    );
    assert_eq!(code, 0);
    assert_eq!(get_out.trim(), "en");
}

#[test]
fn priority_order_cli_env_config_default_and_persistence() {
    let cli = Cli::new();
    cli.configure("language = \"ja\"\n");

    // 1. config.toml -> ja
    let (code, out, _) = cli.run(&["--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("使い方:"), "expected ja help: {out}");

    // 2. NICO_LANG overrides config without mutating config.toml
    let (code, out, _) = cli.run_with_env(&["--help"], &[("NICO_LANG", "zh-TW")]);
    assert_eq!(code, 0);
    assert!(out.contains("用法："), "expected zh-TW help: {out}");
    assert!(!out.contains("使い方:"), "should not be ja: {out}");
    let raw_cfg = std::fs::read_to_string(cli.config_path()).unwrap();
    assert!(raw_cfg.contains("language = \"ja\""));

    // 3. --lang overrides both NICO_LANG and config without mutating config.toml
    let (code, out, _) =
        cli.run_with_env(&["--lang", "zh-CN", "--help"], &[("NICO_LANG", "zh-TW")]);
    assert_eq!(code, 0);
    assert!(out.contains("用法："), "expected zh-CN help: {out}");
    assert!(out.contains("查看 Nico 是否在运行"));
    let raw_cfg = std::fs::read_to_string(cli.config_path()).unwrap();
    assert!(raw_cfg.contains("language = \"ja\""));

    // 4. `nico config set language zh-CN` prints confirmation immediately in zh-CN and persists
    let (code, set_out, _) = cli.run(&["config", "set", "language", "zh-CN"]);
    assert_eq!(code, 0);
    assert!(
        set_out.contains("已保存") && set_out.contains("language"),
        "expected immediate zh-CN confirmation, got: {set_out}"
    );
    let (code, get_out, _) = cli.run(&["config", "get", "language"]);
    assert_eq!(code, 0);
    assert_eq!(get_out.trim(), "zh-CN");
    let (code, help_after, _) = cli.run(&["--help"]);
    assert_eq!(code, 0);
    assert!(help_after.contains("查看 Nico 是否在运行"));
}

#[test]
fn invalid_stored_language_not_masked_by_env_and_repair_works() {
    let cli = Cli::new();
    cli.configure("language = \"fr\"\n");

    // NICO_LANG must not hide invalid config.toml language
    let (code, _, stderr) =
        cli.run_with_env(&["config", "get", "language"], &[("NICO_LANG", "ja")]);
    assert_ne!(
        code, 0,
        "invalid config language must fail even when NICO_LANG is set"
    );
    assert!(
        stderr.contains("fr") && stderr.contains("ja"),
        "stderr: {stderr}"
    );

    // Repair via `nico config set language` works even while stored language is invalid
    let (code, out, _) = cli.run(&["config", "set", "language", "zh-TW"]);
    assert_eq!(code, 0, "repair failed: {out}");
    let (code, out, _) = cli.run(&["config", "get", "language"]);
    assert_eq!(code, 0);
    assert_eq!(out.trim(), "zh-TW");

    // Corrupt TOML still allows `--help` and `config path`
    cli.write_config("this is = [broken toml");
    let (code, help_out, _) = cli.run(&["--lang", "ja", "--help"]);
    assert_eq!(code, 0);
    assert!(help_out.contains("使い方:"));
    let (code, path_out, _) = cli.run(&["config", "path"]);
    assert_eq!(code, 0);
    assert!(path_out.contains("config.toml"));

    // Incomplete config (only provider) still allows `config set language`
    cli.write_config("provider = \"deepseek\"\n");
    let (code, _, stderr) = cli.run(&["config", "set", "language", "ja"]);
    assert_eq!(code, 0, "incomplete config repair failed: {stderr}");
    let (code, out, _) = cli.run(&["config", "get", "language"]);
    assert_eq!(code, 0);
    assert_eq!(out.trim(), "ja");
}

#[test]
fn main_surfaces_snapshot_in_all_four_languages() {
    let cli = Cli::new();
    cli.configure("");
    std::fs::create_dir_all(cli.path("data/nico-agents/credentials")).unwrap();
    std::fs::write(
        cli.path("data/nico-agents/credentials/deepseek.key"),
        "test-key",
    )
    .unwrap();
    std::fs::create_dir_all(cli.path("state/run")).unwrap();
    std::fs::create_dir_all(cli.path("workspace")).unwrap();

    // Initialize workspace cleanly via `workspace init`.
    let (code, _, stderr) = cli.run(&["workspace", "init"]);
    assert_eq!(code, 0, "workspace init failed: {stderr}");

    let expected = [
        (
            "en",
            "Usage:",
            "STATUS",
            "DOCTOR",
            "workspace",
            "CONFIG",
            "not a terminal",
        ),
        (
            "zh-CN",
            "用法：",
            "状态",
            "体检",
            "工作区",
            "配置",
            "不是终端",
        ),
        (
            "zh-TW",
            "用法：",
            "狀態",
            "診斷",
            "工作區",
            "設定",
            "並非終端機",
        ),
        (
            "ja",
            "使い方:",
            "ステータス",
            "診断",
            "ワークスペース",
            "設定",
            "ターミナルではない",
        ),
    ];

    for (lang, help_kw, status_kw, doctor_kw, ws_kw, cfg_kw, setup_kw) in expected {
        let (c, help_out, _) = cli.run(&["--lang", lang, "--help"]);
        assert_eq!(c, 0);
        assert!(
            help_out.contains(help_kw),
            "[{lang}] help missing `{help_kw}`:\n{help_out}"
        );
        assert_no_leaked_keys_or_placeholders(&help_out, &format!("help {lang}"));

        let (c, status_out, _) = cli.run(&["--lang", lang, "status"]);
        assert!(
            c == 0 || c == 1 || c == 2,
            "[{lang}] status unexpected exit {c}"
        );
        assert!(
            status_out.contains(status_kw),
            "[{lang}] status missing `{status_kw}`:\n{status_out}"
        );
        assert_no_leaked_keys_or_placeholders(&status_out, &format!("status {lang}"));

        let (_, doctor_out, _) = cli.run(&["--lang", lang, "doctor"]);
        assert!(
            doctor_out.contains(doctor_kw),
            "[{lang}] doctor missing `{doctor_kw}`:\n{doctor_out}"
        );
        assert_no_leaked_keys_or_placeholders(&doctor_out, &format!("doctor {lang}"));

        let (c, ws_out, _) = cli.run(&["--lang", lang, "workspace"]);
        assert_eq!(c, 0);
        assert!(
            ws_out.contains(ws_kw),
            "[{lang}] workspace missing `{ws_kw}`:\n{ws_out}"
        );
        assert_no_leaked_keys_or_placeholders(&ws_out, &format!("workspace {lang}"));

        let (c, cfg_out, _) = cli.run(&["--lang", lang, "config"]);
        assert_eq!(c, 0);
        assert!(
            cfg_out.contains(cfg_kw),
            "[{lang}] config missing `{cfg_kw}`:\n{cfg_out}"
        );
        assert_no_leaked_keys_or_placeholders(&cfg_out, &format!("config {lang}"));

        // Non-interactive `setup` exits 3 without creating anything and prints localized instructions.
        let (c, setup_out, _) = cli.run(&["--lang", lang, "setup"]);
        assert_eq!(c, 3, "[{lang}] non-interactive setup exit {c}: {setup_out}");
        assert!(
            setup_out.contains(setup_kw),
            "[{lang}] setup missing `{setup_kw}`:\n{setup_out}"
        );
        assert_no_leaked_keys_or_placeholders(&setup_out, &format!("setup {lang}"));
    }

    // Distinct wording between Simplified and Traditional Chinese
    let (_, cn_doctor, _) = cli.run(&["--lang", "zh-CN", "doctor"]);
    let (_, tw_doctor, _) = cli.run(&["--lang", "zh-TW", "doctor"]);
    assert_ne!(cn_doctor, tw_doctor);
    assert!(cn_doctor.contains("体检"));
    assert!(tw_doctor.contains("診斷"));
}

#[test]
fn machine_readable_json_is_invariant_across_all_languages() {
    let cli = Cli::new();
    cli.configure("");
    std::fs::create_dir_all(cli.path("data/nico-agents/credentials")).unwrap();
    std::fs::write(
        cli.path("data/nico-agents/credentials/deepseek.key"),
        "test-key",
    )
    .unwrap();
    std::fs::create_dir_all(cli.path("state/run")).unwrap();
    std::fs::create_dir_all(cli.path("workspace/memory")).unwrap();

    let (code, base_status_raw, _) = cli.run(&["--lang", "en", "status", "--json"]);
    assert!(
        code == 0 || code == 1 || code == 2,
        "status --json exit {code}"
    );
    let base_status: Value = serde_json::from_str(&base_status_raw).unwrap();

    let (base_doc_code, base_doctor_raw, _) = cli.run(&["--lang", "en", "doctor", "--json"]);
    let base_doctor: Value = serde_json::from_str(&base_doctor_raw).unwrap();

    for lang in ["zh-CN", "zh-TW", "ja"] {
        let (code, status_raw, _) = cli.run(&["--lang", lang, "status", "--json"]);
        assert!(code == 0 || code == 1 || code == 2);
        let status_json: Value = serde_json::from_str(&status_raw).unwrap();
        assert_eq!(
            status_json, base_status,
            "status --json drifted in `{lang}`:\n{status_raw}\nvs en:\n{base_status_raw}"
        );

        let (doc_code, doctor_raw, _) = cli.run(&["--lang", lang, "doctor", "--json"]);
        assert_eq!(doc_code, base_doc_code);
        let doctor_json: Value = serde_json::from_str(&doctor_raw).unwrap();
        assert_eq!(
            doctor_json, base_doctor,
            "doctor --json drifted in `{lang}`:\n{doctor_raw}\nvs en:\n{base_doctor_raw}"
        );
    }
}

#[test]
fn cjk_display_width_ascii_no_color_narrow_and_c_locale() {
    let cli = Cli::new();
    cli.configure("");
    std::fs::create_dir_all(cli.path("state/run")).unwrap();
    std::fs::create_dir_all(cli.path("workspace")).unwrap();

    // `--ascii` keeps Chinese text and avoids Unicode Braille/box-drawing characters.
    let (code, ascii_status, _) = cli.run(&["--lang", "zh-CN", "--ascii", "status"]);
    assert!(code == 0 || code == 1 || code == 2);
    assert!(ascii_status.contains("状态"), "{ascii_status}");
    assert!(!ascii_status.contains('─'));
    assert!(!ascii_status.contains('\u{2800}'));
    assert!(!ascii_status.contains('\x1b'));

    // `doctor` under CJK has aligned check values regardless of CJK label width (`COLUMNS=48`).
    let (_, zh_doctor, _) = cli.run_with_env(&["--lang", "zh-CN", "doctor"], &[("COLUMNS", "48")]);
    assert!(zh_doctor.contains("体检"), "{zh_doctor}");
    let col_of = |needle: &str| {
        zh_doctor
            .lines()
            .find_map(|l| l.find(needle).map(|pos| display_width(&l[..pos])))
            .unwrap_or_else(|| panic!("missing `{needle}` in:\n{zh_doctor}"))
    };
    let c1 = col_of(&format!("{} ", std::env::consts::OS));
    let c2 = col_of("动态链接");
    let c3 = col_of("已跳过");
    assert_eq!(c1, c2, "CJK column misaligned in doctor:\n{zh_doctor}");
    assert_eq!(c2, c3, "CJK column misaligned in doctor:\n{zh_doctor}");

    // Non-UTF-8 C locale (`LC_ALL=C`) does not crash or garble ASCII structure.
    let (code, c_loc_help, _) = cli.run_with_env(&["--lang", "ja", "--help"], &[("LC_ALL", "C")]);
    assert_eq!(code, 0);
    assert!(c_loc_help.contains("使い方:"));
}

#[test]
fn upgrade_preserves_comments_unknown_keys_and_never_touches_workspace_docs() {
    let cli = Cli::new();
    let ws = cli.path("workspace");
    let creds = cli.path("data/nico-agents/credentials");
    let sessions = cli.path("state/sessions");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&creds).unwrap();
    std::fs::create_dir_all(&sessions).unwrap();

    // v0.4.1-style config without `language`
    let v041_cfg = format!(
        "# user top comment\nprovider = \"deepseek\"\nmodel = \"deepseek-chat\"\ncustom_unknown_flag = \"keep-me\"\nhome = {:?}\nworkspace = {:?}\n",
        cli.path("state").to_string_lossy(),
        ws.to_string_lossy(),
    );
    cli.write_config(&v041_cfg);

    let files_to_protect = [
        (
            ws.join("AGENTS.md"),
            b"# Custom AGENTS\nKeep English or Japanese.\n".as_slice(),
        ),
        (ws.join("SOUL.md"), b"# Custom SOUL\n".as_slice()),
        (ws.join("USER.md"), b"# User notes\n".as_slice()),
        (ws.join("MEMORY.md"), b"- User prefers Chinese\n".as_slice()),
        (ws.join("DREAM.md"), b"# Custom DREAM\n".as_slice()),
        (creds.join("deepseek.key"), b"sk-test-12345".as_slice()),
        (
            sessions.join("s1.jsonl"),
            b"{\"role\":\"user\",\"text\":\"hello\"}\n".as_slice(),
        ),
    ];
    for (p, bytes) in &files_to_protect {
        std::fs::write(p, bytes).unwrap();
    }

    // Missing `language` defaults to `en`
    let (code, get_out, _) = cli.run(&["config", "get", "language"]);
    assert_eq!(code, 0);
    assert_eq!(get_out.trim(), "en");

    // Persist `language = "zh-CN"` and run multiple localized commands
    let (code, _, err) = cli.run(&["config", "set", "language", "zh-CN"]);
    assert_eq!(code, 0, "set language failed: {err}");
    let _ = cli.run(&["status"]);
    let _ = cli.run(&["--lang", "ja", "doctor"]);
    let _ = cli.run(&["--lang", "zh-TW", "workspace"]);

    let updated_cfg = std::fs::read_to_string(cli.config_path()).unwrap();
    assert!(updated_cfg.contains("# user top comment"));
    assert!(updated_cfg.contains("custom_unknown_flag = \"keep-me\""));
    assert!(updated_cfg.contains("language = \"zh-CN\""));

    for (p, expected_bytes) in &files_to_protect {
        let actual = std::fs::read(p).unwrap();
        assert_eq!(
            &actual,
            expected_bytes,
            "protected file was altered: {}",
            p.display()
        );
    }
}

#[cfg(unix)]
#[test]
fn interactive_pty_setup_prompts_language_first_for_fresh_install() {
    let bin = env!("CARGO_BIN_EXE_nico-agents");
    // Run `nico setup` inside a real Python PTY for each language, choose that
    // language, then Ctrl-C after the localized workspace step. The language
    // picker must come first and every later line must use the chosen language.
    let script = r#"
import os, pty, select, subprocess, time, sys
binary, choice, welcome, question = sys.argv[1:5]
master, slave = pty.openpty()
env = os.environ.copy()
for k in ("NICO_CONFIG", "NICO_LANG", "NICO_INSTALLER_LANG"):
    env.pop(k, None)
env["NO_COLOR"] = "1"
p = subprocess.Popen(
    [binary, "setup"],
    stdin=slave, stdout=slave, stderr=slave,
    env=env, close_fds=True, start_new_session=True
)
os.close(slave)
out = bytearray()
sent_lang = False
deadline = time.time() + 10.0
while time.time() < deadline:
    r, _, _ = select.select([master], [], [], 0.1)
    if master in r:
        try:
            chunk = os.read(master, 4096)
        except OSError:
            break
        if not chunk:
            break
        out.extend(chunk)
        text = out.decode("utf-8", "replace")
        if not sent_lang and "Choose your language" in text and "1-4 [1]" in text:
            os.write(master, (choice + "\n").encode())
            sent_lang = True
        elif sent_lang and welcome in text and question in text and "1-2 [1]" in text:
            os.close(master)
            p.terminate()
            p.wait(timeout=3)
            print(text)
            sys.exit(0)
    elif p.poll() is not None:
        break
p.kill()
print(out.decode("utf-8", "replace"), file=sys.stderr)
sys.exit(1)
"#;
    let expected = [
        ("en", "1", "WELCOME TO NICO", "Where should Nico live?"),
        ("zh-CN", "2", "欢迎使用 NICO", "希望 Nico 把家安在哪里"),
        (
            "zh-TW",
            "3",
            "歡迎使用 NICO",
            "希望將 Nico 的工作區設在哪裡",
        ),
        (
            "ja",
            "4",
            "NICO へようこそ",
            "Nico のワークスペースをどこに置きますか",
        ),
    ];
    for (lang, choice, welcome, question) in expected {
        let cli = Cli::new();
        let output = Command::new("python3")
            .args(["-c", script, bin, choice, welcome, question])
            .env("HOME", cli.path("home"))
            .env("XDG_CONFIG_HOME", cli.path("config"))
            .env("XDG_DATA_HOME", cli.path("data"))
            .env("XDG_STATE_HOME", cli.path("state"))
            .env("NICO_WORKSPACE", cli.path("pty-ws"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "PTY interactive setup failed for {lang}:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        let lang_pos = stdout.find("Choose your language").unwrap();
        let welcome_pos = stdout
            .find(welcome)
            .unwrap_or_else(|| panic!("[{lang}] missing `{welcome}` in:\n{stdout}"));
        let ws_pos = stdout
            .find(question)
            .unwrap_or_else(|| panic!("[{lang}] missing `{question}` in:\n{stdout}"));
        assert!(
            lang_pos < welcome_pos && welcome_pos < ws_pos,
            "[{lang}] unexpected order in:\n{stdout}"
        );
        assert!(
            stdout.contains("English")
                && stdout.contains("简体中文")
                && stdout.contains("繁體中文")
                && stdout.contains("日本語"),
            "[{lang}] language menu does not use native names:\n{stdout}"
        );
        // The setup language choice is persisted for later commands.
        let (code, get_out, _) = cli.run(&["config", "get", "language"]);
        assert_eq!(code, 0, "[{lang}] config get language failed");
        assert_eq!(get_out.trim(), lang, "[{lang}] language was not persisted");
    }
}

#[allow(dead_code)]
fn _touch_unused(_: &Path) {}
