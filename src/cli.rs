//! The command line.
//!
//! The parser is written by hand, like the rest of the runtime: the command set
//! is small and stable, and every option is documented in one place. `nico` and
//! `nico-agents` are the same binary; the old command names keep working
//! (`workspace`, `quarantine`, `auth <provider>`, `chat <session> <message>`),
//! because v0.1 and v0.2 deployments must not break on upgrade.

use crate::i18n::{t, tn, tr};
use crate::{
    agent, art,
    auth::{self},
    config::Config,
    configure, doctor, dream, i18n,
    ilink::{self, Endpoint},
    install, paths, service, setup, state, status, uninstall, update,
    ux::{Accent, Depth, Ui},
};
use anyhow::{Context, Result, bail};
use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Exit codes, documented in the README.
pub const OK: i32 = 0;
pub const FAILURE: i32 = 1;
pub const USAGE_CODE: i32 = 2;
pub const NEEDS_SETUP: i32 = 3;

#[derive(Debug)]
pub enum Command {
    Help(Option<String>),
    Version,
    Setup(setup::Options),
    Status {
        json: bool,
    },
    Doctor {
        network: bool,
        json: bool,
    },
    ConfigShow,
    ConfigPath,
    ConfigEdit,
    ConfigGet(String),
    ConfigSet(Vec<(String, String)>),
    ConfigUnset(String),
    Auth {
        target: String,
    },
    Chat {
        session: String,
        message: Option<String>,
    },
    Serve,
    Start,
    Stop,
    Restart,
    Service {
        action: String,
    },
    Logs {
        follow: bool,
        lines: usize,
    },
    Update(update::Options),
    Uninstall(uninstall::Options),
    Dream {
        force: bool,
    },
    Workspace {
        action: String,
    },
    Quarantine {
        action: String,
        name: Option<String>,
        force: bool,
    },
}

/// Parses `argv` (without the program name).
pub fn parse(argv: Vec<String>) -> Result<Command> {
    let mut args = argv;
    if args.is_empty() {
        return Ok(Command::Help(None));
    }
    let command = args.remove(0);
    let help = take_flag(&mut args, &["-h", "--help"]);
    match command.as_str() {
        "-V" | "--version" | "version" => Ok(Command::Version),
        "help" => Ok(Command::Help(args.first().cloned())),
        "-h" | "--help" => Ok(Command::Help(None)),
        "setup" => {
            if help {
                return Ok(Command::Help(Some("setup".into())));
            }
            Ok(Command::Setup(setup::Options {
                workspace: take_value(&mut args, &["--workspace", "-w"])?,
                provider: take_value(&mut args, &["--provider"])?,
                model: take_value(&mut args, &["--model"])?,
                terminal_only: take_flag(&mut args, &["--terminal-only"]),
                no_service: take_flag(&mut args, &["--no-service"]),
                no_dream: take_flag(&mut args, &["--no-dream"]),
                language_source: i18n::Source::Default,
            }))
        }
        "status" => {
            if help {
                return Ok(Command::Help(Some("status".into())));
            }
            Ok(Command::Status {
                json: take_flag(&mut args, &["--json"]),
            })
        }
        "doctor" => {
            if help {
                return Ok(Command::Help(Some("doctor".into())));
            }
            let network = take_flag(&mut args, &["--network"]);
            Ok(Command::Doctor {
                network,
                json: take_flag(&mut args, &["--json"]),
            })
        }
        "config" => {
            if help {
                return Ok(Command::Help(Some("config".into())));
            }
            let action = args.first().cloned();
            match action.as_deref() {
                None => Ok(Command::ConfigShow),
                Some("path") => Ok(Command::ConfigPath),
                Some("edit") => Ok(Command::ConfigEdit),
                Some("get") => {
                    args.remove(0);
                    Ok(Command::ConfigGet(
                        args.first()
                            .cloned()
                            .with_context(|| t("cli.err.config_get_usage"))?,
                    ))
                }
                Some("set") => {
                    let (pairs, remainder) = args[1..].as_chunks::<2>();
                    if pairs.is_empty() || !remainder.is_empty() {
                        bail!("{}", t("cli.err.config_set_usage"));
                    }
                    Ok(Command::ConfigSet(
                        pairs
                            .iter()
                            .map(|[key, value]| (key.clone(), value.clone()))
                            .collect(),
                    ))
                }
                Some("unset") if args.len() == 2 => Ok(Command::ConfigUnset(args.remove(1))),
                Some("unset") => bail!("{}", t("cli.err.config_unset_usage")),
                Some(other) => bail!("{}", tr("cli.err.config_unknown", &[("cmd", &other)])),
            }
        }
        "auth" => {
            if help {
                return Ok(Command::Help(Some("auth".into())));
            }
            let target = args.first().cloned().unwrap_or_else(|| "status".to_owned());
            Ok(Command::Auth { target })
        }
        "chat" => {
            if help {
                return Ok(Command::Help(Some("chat".into())));
            }
            let session = args
                .first()
                .cloned()
                .unwrap_or_else(|| "terminal".to_owned());
            let message = if args.len() > 1 {
                Some(args[1..].join(" "))
            } else {
                None
            };
            Ok(Command::Chat { session, message })
        }
        "serve" => {
            if help {
                return Ok(Command::Help(Some("serve".into())));
            }
            Ok(Command::Serve)
        }
        "start" => Ok(Command::Start),
        "stop" => Ok(Command::Stop),
        "restart" => Ok(Command::Restart),
        "service" => {
            if help {
                return Ok(Command::Help(Some("service".into())));
            }
            Ok(Command::Service {
                action: args.first().cloned().unwrap_or_else(|| "status".to_owned()),
            })
        }
        "logs" | "log" => {
            if help {
                return Ok(Command::Help(Some("logs".into())));
            }
            let follow = take_flag(&mut args, &["--follow", "-f"]);
            let lines = match take_value(&mut args, &["--lines", "-n"])? {
                Some(value) => value
                    .parse::<usize>()
                    .with_context(|| t("cli.err.lines_number"))?
                    .clamp(1, 10_000),
                None => 40,
            };
            Ok(Command::Logs { follow, lines })
        }
        "update" => {
            if help {
                return Ok(Command::Help(Some("update".into())));
            }
            let options = update::Options {
                check: take_flag(&mut args, &["--check"]),
                version: take_value(&mut args, &["--version", "--to"])?,
                yes: take_flag(&mut args, &["--yes", "-y"]),
                api_url: take_value(&mut args, &["--api-url"])?,
                download_url: take_value(&mut args, &["--download-url"])?,
                mirror: take_value(&mut args, &["--mirror"])?,
            };
            if options.mirror.is_some() && options.download_url.is_some() {
                bail!("{}", t("cli.err.update_conflict"));
            }
            if let Some(arg) = args.first() {
                bail!("{}", tr("cli.err.update_unknown", &[("arg", arg)]));
            }
            Ok(Command::Update(options))
        }
        "uninstall" => {
            if help {
                return Ok(Command::Help(Some("uninstall".into())));
            }
            Ok(Command::Uninstall(uninstall::Options {
                purge: take_flag(&mut args, &["--purge"]),
                yes: take_flag(&mut args, &["--yes", "-y"]),
            }))
        }
        "dream" => {
            if help {
                return Ok(Command::Help(Some("dream".into())));
            }
            let force = take_flag(&mut args, &["--force"]);
            if let Some(extra) = args.first() {
                bail!("{}", tr("cli.err.dream_extra", &[("arg", &extra)]));
            }
            Ok(Command::Dream { force })
        }
        "workspace" => {
            let action = args.first().cloned().unwrap_or_else(|| "status".to_owned());
            match action.as_str() {
                "init" | "status" => Ok(Command::Workspace { action }),
                other => bail!("{}", tr("cli.err.workspace_unknown", &[("cmd", &other)])),
            }
        }
        "quarantine" => {
            if help {
                return Ok(Command::Help(Some("quarantine".into())));
            }
            let action = args.first().cloned().unwrap_or_else(|| "list".to_owned());
            let name = args.get(1).cloned();
            let force = take_flag(&mut args, &["--force-unsafe"]);
            Ok(Command::Quarantine {
                action,
                name,
                force,
            })
        }
        other => bail!("{}", tr("cli.err.unknown_command", &[("cmd", &other)])),
    }
}

fn take_flag(args: &mut Vec<String>, names: &[&str]) -> bool {
    if let Some(index) = args.iter().position(|arg| names.contains(&arg.as_str())) {
        args.remove(index);
        return true;
    }
    false
}

fn take_value(args: &mut Vec<String>, names: &[&str]) -> Result<Option<String>> {
    if let Some(index) = args.iter().position(|arg| names.contains(&arg.as_str())) {
        args.remove(index);
        if index < args.len() {
            return Ok(Some(args.remove(index)));
        }
        bail!("{}", tr("cli.err.needs_value", &[("flag", &names[0])]));
    }
    Ok(None)
}

/// Removes `--lang <code>` / `--lang=<code>` from anywhere in `args`.
fn take_lang(args: &mut Vec<String>) -> Result<Option<String>> {
    if let Some(index) = args.iter().position(|arg| arg.starts_with("--lang=")) {
        let arg = args.remove(index);
        return Ok(Some(arg["--lang=".len()..].to_owned()));
    }
    if let Some(index) = args.iter().position(|arg| arg == "--lang") {
        args.remove(index);
        if index < args.len() {
            return Ok(Some(args.remove(index)));
        }
        bail!(
            "{}",
            i18n::tr("cli.err.needs_value", &[("flag", &"--lang")])
        );
    }
    Ok(None)
}

/// Chooses the interface language for this process: `--lang`, `NICO_LANG`,
/// the config file, English. It reads the file as plain text so that a config
/// with unrelated problems never takes `--help` or the repair commands down.
fn select_language(flag: Option<&str>) -> Result<(i18n::Lang, i18n::Source), String> {
    let text = paths::config_file()
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let env = std::env::var("NICO_LANG").ok();
    i18n::resolve(flag, env.as_deref(), &text)
}

/// Entry point used by `main`; returns the process exit code.
pub async fn main() -> Result<i32> {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    let no_color = take_flag(&mut argv, &["--no-color"]);
    let ascii = take_flag(&mut argv, &["--ascii"]);
    let mut ui = Ui::detect();
    if no_color {
        ui.depth = Depth::None;
    }
    if ascii {
        ui.unicode = false;
    }
    if let Ok((base_lang, _)) = select_language(None) {
        i18n::set_current(base_lang);
    }
    let lang_flag = match take_lang(&mut argv) {
        Ok(flag) => flag,
        Err(error) => {
            crate::ux::error(format!("{}: {error}", ui.fail(&t("common.error"))));
            return Ok(USAGE_CODE);
        }
    };
    let (language, language_source) = match select_language(lang_flag.as_deref()) {
        Ok(chosen) => chosen,
        Err(bad) => {
            crate::ux::error(format!(
                "{}: {}",
                ui.fail(&t("common.error")),
                i18n::tr(
                    "cli.err.bad_lang",
                    &[("value", &bad), ("supported", &i18n::supported())]
                )
            ));
            return Ok(USAGE_CODE);
        }
    };
    i18n::set_current(language);
    let json_hint = argv.iter().any(|arg| arg == "--json");
    let mut command = match parse(argv) {
        Ok(command) => command,
        Err(error) => {
            crate::ux::error(format!("{}: {error}", ui.fail(&i18n::t("common.error"))));
            return Ok(USAGE_CODE);
        }
    };
    if let Command::Setup(options) = &mut command {
        options.language_source = language_source;
    }
    let machine = json_hint && matches!(command, Command::Status { .. } | Command::Doctor { .. });
    let ui = if machine { Ui::plain() } else { ui };
    let result = run(command, ui.clone()).await;
    match result {
        Ok(code) => Ok(code),
        Err(error) => {
            crate::ux::error(format!(
                "{}: {}",
                ui.fail(&i18n::t("common.error")),
                format!("{error:#}").replace('\n', "\n  ")
            ));
            Ok(FAILURE)
        }
    }
}

async fn run(command: Command, ui: Ui) -> Result<i32> {
    match command {
        Command::Help(topic) => {
            println!("{}", help_text(topic.as_deref()));
            Ok(OK)
        }
        Command::Version => {
            println!("nico {VERSION}");
            Ok(OK)
        }
        Command::Setup(options) => setup::run(ui, options).await,
        Command::Status { json } => {
            let snapshot = status::collect()?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&status::render_json(&snapshot))?
                );
            } else {
                for line in status::render(&ui, &snapshot) {
                    crate::ux::line(line);
                }
            }
            Ok(status::exit_code(&snapshot))
        }
        Command::Doctor { network, json } => {
            let report = doctor::run(&ui, network).await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&doctor::render_json(&report))?
                );
            } else {
                for line in doctor::render(&ui, &report) {
                    crate::ux::line(line);
                }
            }
            Ok(doctor::exit_code(&report))
        }
        Command::ConfigShow => {
            configure::show(&ui)?;
            Ok(OK)
        }
        Command::ConfigPath => {
            crate::ux::line(paths::config_file()?.display().to_string());
            Ok(OK)
        }
        Command::ConfigEdit => {
            configure::edit()?;
            Ok(OK)
        }
        Command::ConfigGet(key) => {
            configure::get(&key)?;
            Ok(OK)
        }
        Command::ConfigSet(values) => {
            use crate::release_source::Source;
            let release_only = values
                .iter()
                .all(|(key, _)| Source::from_key(key).is_some());
            let path = if release_only {
                let edits = values
                    .iter()
                    .map(|(key, value)| {
                        (
                            Source::from_key(key).expect("release source key"),
                            Some(value.as_str()),
                        )
                    })
                    .collect::<Vec<_>>();
                configure::edit_release_sources(&edits)?
            } else if let [(key, value)] = values.as_slice() {
                let path = configure::set(key, value)?;
                if key == "language"
                    && let Some(lang) = i18n::Lang::parse(value)
                {
                    i18n::set_current(lang);
                }
                path
            } else {
                bail!("{}", t("cli.err.config_set_batch"));
            };
            for (key, _) in values {
                report_config_change(&ui, &key, &path, i18n::key("config.saved"));
            }
            if !release_only && running_service() {
                crate::ux::line(format!("  {}", ui.warn(&t("config.service_old"))));
                crate::ux::line(format!("  {}", ui.dim(&t("config.service_restart"))));
            }
            Ok(OK)
        }
        Command::ConfigUnset(key) => {
            if crate::release_source::Source::from_key(&key).is_none() {
                bail!("{}", t("cli.err.config_unset_usage"));
            }
            let path = configure::unset(&key)?;
            report_config_change(&ui, &key, &path, i18n::key("config.unset"));
            Ok(OK)
        }
        Command::Auth { target } => auth_command(&ui, &target).await,
        Command::Chat { session, message } => chat(&ui, &session, message).await,
        Command::Serve => serve().await,
        Command::Start => service_action(&ui, "start"),
        Command::Stop => service_action(&ui, "stop"),
        Command::Restart => service_action(&ui, "restart"),
        Command::Service { action } => match action.as_str() {
            "install" => service_install(&ui),
            "uninstall" | "remove" => service_uninstall(&ui),
            "enable" | "disable" | "start" | "stop" | "restart" => service_action(&ui, &action),
            "status" => service_status(&ui),
            "logs" => {
                service::logs(40, false)?;
                Ok(OK)
            }
            other => bail!("{}", tr("cli.err.service_unknown", &[("action", &other)])),
        },
        Command::Logs { follow, lines } => {
            check_systemd()?;
            service::logs(lines, follow)?;
            Ok(OK)
        }
        Command::Update(options) => update::run(&ui, options).await,
        Command::Uninstall(options) => uninstall::run(&ui, options),
        Command::Dream { force } => dream_command(force).await,
        Command::Workspace { action } => workspace_command(&action),
        Command::Quarantine {
            action,
            name,
            force,
        } => quarantine_command(&action, name.as_deref(), force),
    }
}

fn report_config_change(ui: &Ui, key: &str, path: &std::path::Path, message: &str) {
    crate::ux::line(tr(
        message,
        &[
            ("saved", &ui.ok(&t("config.saved_label"))),
            ("key", &key),
            ("path", &path.display()),
        ],
    ));
}

fn running_service() -> bool {
    service::availability().is_supported() && service::is_active().unwrap_or(false)
}

/// The PID of a live receiver that systemd does not own, if any.
///
/// Liveness is decided by the runtime record (same boot, same process, fresh
/// heartbeat), not by "a PID exists", so a stale record cannot block a start.
fn foreground_receiver_pid() -> Option<u32> {
    if running_service() {
        return None;
    }
    let config = Config::load().ok()?;
    let runtime = state::load(&config.home).ok().flatten()?;
    runtime
        .is_live(crate::runtime::now_ms())
        .then_some(runtime.pid)
}

fn check_systemd() -> Result<()> {
    let availability = service::availability();
    match &availability {
        service::Availability::Systemd => Ok(()),
        service::Availability::Unsupported(reason) => {
            let msg = availability.localized().unwrap_or_else(|| reason.clone());
            bail!("{}", tr("service.err.unavailable", &[("reason", &msg)]))
        }
    }
}

fn service_install(ui: &Ui) -> Result<i32> {
    check_systemd()?;
    let installation = service::Installation::detect(install::binary_path()?)?;
    let path = service::install(&installation, service::StartMode::No)?;
    crate::ux::line(format!(
        "{} {}",
        ui.ok(&t("service.installed")),
        path.display()
    ));
    if service::is_active().unwrap_or(false) {
        crate::ux::line(format!(
            "  {}",
            ui.dim(&t("service.installed_running_note"))
        ));
    } else {
        crate::ux::line(format!("  {}", ui.dim(&t("service.installed_start_note"))));
    }
    Ok(OK)
}

fn service_uninstall(ui: &Ui) -> Result<i32> {
    check_systemd()?;
    if service::status()?.is_none() {
        crate::ux::line(format!("  {}", ui.dim(&t("service.none_to_remove"))));
        return Ok(OK);
    }
    service::stop()?;
    service::disable()?;
    if service::remove_unit()? {
        service::daemon_reload()?;
        crate::ux::line(ui.ok(&t("service.unit_removed")));
    }
    Ok(OK)
}

fn service_action(ui: &Ui, action: &str) -> Result<i32> {
    check_systemd()?;
    if service::status()?.is_none() {
        bail!("{}", t("service.not_installed_err"));
    }
    match action {
        "start" => {
            // A foreground receiver already owns the channel lock; starting the
            // unit would only make systemd spawn a process that exits at once.
            if let Some(pid) = foreground_receiver_pid() {
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&tr("service.fg_running_start", &[("pid", &pid)]))
                ));
                crate::ux::line(format!("  {}", ui.dim(&t("service.fg_stop_first"))));
                return Ok(FAILURE);
            }
            service::start()?;
            crate::ux::line(ui.ok(&t("service.started")));
            crate::ux::line(format!("  {}", ui.dim(&t("service.watch_logs"))));
        }
        "stop" => {
            service::stop()?;
            crate::ux::line(ui.ok(&t("service.stopped")));
            if let Some(pid) = foreground_receiver_pid() {
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&tr("service.fg_still_running", &[("pid", &pid)]))
                ));
            }
        }
        "restart" => {
            if let Some(pid) = foreground_receiver_pid() {
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&tr("service.fg_holds_lock", &[("pid", &pid)]))
                ));
            }
            service::restart()?;
            crate::ux::line(ui.ok(&t("service.restarted")));
        }
        "enable" => {
            service::enable()?;
            crate::ux::line(ui.ok(&t("service.enabled")));
        }
        "disable" => {
            service::disable()?;
            crate::ux::line(ui.ok(&t("service.disabled")));
        }
        other => bail!("{}", tr("service.unknown_action", &[("action", &other)])),
    }
    Ok(OK)
}

fn service_status(ui: &Ui) -> Result<i32> {
    check_systemd()?;
    match service::status()? {
        None => {
            crate::ux::line(format!("  {}", ui.dim(&t("service.none_installed"))));
            Ok(2)
        }
        Some(status) => {
            crate::ux::line(format!(
                "  {}",
                tr(
                    "service.status_line",
                    &[
                        ("label", &ui.dim(&t("service.status_label"))),
                        ("active", &status.active_state),
                        ("sub", &status.sub_state),
                        ("pid", &status.main_pid),
                    ]
                )
            ));
            Ok(if status.is_active() { OK } else { FAILURE })
        }
    }
}

async fn auth_command(ui: &Ui, target: &str) -> Result<i32> {
    match target {
        "deepseek" => {
            auth::set_deepseek()?;
            Ok(OK)
        }
        "openai" => {
            crate::openai::login().await?;
            Ok(OK)
        }
        "ilink" | "wechat" => {
            ilink::login().await?;
            Ok(OK)
        }
        "status" | "list" => {
            let model_lbl = t("auth.status.row_model");
            let wechat_lbl = t("auth.status.row_wechat");
            let col = crate::ux::display_width(&model_lbl)
                .max(crate::ux::display_width(&wechat_lbl))
                .max(10);
            let row = |name: &str, state: &str, hint: &str| {
                let value = if state.is_empty() {
                    ui.dim(&tr("auth.status.missing_hint", &[("hint", &hint)]))
                } else {
                    ui.ok(state)
                };
                ui.row(name, &value, col)
            };
            crate::ux::line(format!("  {}", ui.title(&t("auth.status.title"))));
            crate::ux::line("");
            if let Ok(dir) = auth::directory() {
                crate::ux::line(format!("  {}", ui.dim(&dir.display().to_string())));
            }
            let provider = settings()?.provider;
            // Possession is not validity: the wording says which is which.
            let model = auth::model_credential(&provider);
            let model_state = if model.is_missing() {
                String::new()
            } else {
                model.describe()
            };
            crate::ux::line(row(
                &model_lbl,
                &model_state,
                &format!("nico auth {provider}"),
            ));
            let wechat = if auth::ilink_present() {
                t("auth.status.wechat_bound")
            } else {
                String::new()
            };
            crate::ux::line(row(&wechat_lbl, &wechat, "nico auth ilink"));
            crate::ux::line("");
            Ok(OK)
        }
        other => {
            bail!("{}", tr("cli.err.auth_unknown", &[("target", &other)]))
        }
    }
}

fn settings() -> Result<agent::Settings> {
    Ok(agent::Settings::from_config(&Config::load()?))
}

#[cfg(unix)]
async fn interrupt_signal() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

#[cfg(not(unix))]
async fn interrupt_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

async fn run_with_interrupt<T, F: std::future::Future<Output = Result<T>>>(future: F) -> Result<T> {
    tokio::select! {
        result = future => result,
        _ = interrupt_signal() => {
            crate::tools::kill_all_children();
            crate::tools::cleanup_temp_files();
            bail!("{}", t("common.interrupted"));
        }
    }
}

async fn chat(ui: &Ui, session: &str, message: Option<String>) -> Result<i32> {
    crate::session::validate_name(session)?;
    let settings = settings()?;
    crate::tools::check_execution_policy(settings.allow_write)?;
    agent::prepare(&settings)?;
    let outcome = match message {
        Some(message) => {
            let reply =
                run_with_interrupt(agent::run_turn(&settings, session, &message, true)).await?;
            if !reply.is_empty() {
                println!();
            }
            Ok(OK)
        }
        None if io::stdin().is_terminal() => {
            for line in setup::chat_greeting(ui) {
                crate::ux::line(line);
            }
            loop {
                let mut input = String::new();
                print!("{} ", ui.accent(Accent::Pink, ui.symbol("prompt")));
                io::stdout().flush()?;
                if io::stdin().read_line(&mut input)? == 0 {
                    break;
                }
                let text = input.trim();
                if text.is_empty() {
                    continue;
                }
                if matches!(text, "/exit" | "/quit" | "exit" | "quit") {
                    break;
                }
                match run_with_interrupt(agent::run_turn(&settings, session, text, true)).await {
                    Ok(reply) => {
                        if !reply.is_empty() {
                            println!();
                        }
                        println!();
                    }
                    Err(error) => {
                        crate::ux::line(format!("  {}", ui.fail(&setup::one_line(&error))));
                    }
                }
            }
            crate::ux::line(format!("  {}", ui.dim(&t("chat.goodbye"))));
            Ok(OK)
        }
        None => {
            let mut text = String::new();
            io::stdin().take(32 * 1024 + 1).read_to_string(&mut text)?;
            if text.trim().is_empty() {
                bail!("{}", t("chat.no_message"));
            }
            let reply =
                run_with_interrupt(agent::run_turn(&settings, session, &text, true)).await?;
            if !reply.is_empty() {
                println!();
            }
            Ok(OK)
        }
    };
    crate::tools::cleanup_temp_files();
    outcome
}

async fn serve() -> Result<i32> {
    let settings = settings()?;
    // Fail closed if a legacy v0.3 deployment has `allow_write = false`:
    // never silently start serving `bash` with OS-account privileges.
    crate::tools::check_execution_policy(settings.allow_write)?;
    // Creating the skeleton is idempotent and never overwrites a document, so an
    // upgraded deployment with an older workspace keeps working without a manual
    // `workspace init` (v0.2 behaved the same way).
    agent::prepare(&settings)?;
    let secret = auth::prepare().with_context(|| t("serve.wechat_not_configured"))?;
    // A second receiver is not a failure to retry: it exits with a dedicated code
    // that the generated unit lists in `RestartPreventExitStatus=`, so two
    // instances can never turn into a restart loop.
    let lock = match ilink::try_acquire_receiver_lock(&secret)? {
        Some(lock) => lock,
        None => {
            let ui = Ui::detect();
            crate::ux::error(tr(
                "serve.already_running",
                &[("prefix", &ui.warn(&t("serve.not_started_label")))],
            ));
            crate::ux::error(format!("  {}", ui.dim(&t("serve.stop_other"))));
            return Ok(service::ALREADY_RUNNING_EXIT);
        }
    };
    let endpoint = Endpoint::from_private_store_with(secret, &lock)
        .with_context(|| t("serve.wechat_not_configured"))?;
    ilink::serve(endpoint, settings).await?;
    Ok(OK)
}

async fn dream_command(force: bool) -> Result<i32> {
    let settings = settings()?;
    crate::tools::check_execution_policy(settings.allow_write)?;
    agent::prepare(&settings)?;
    let ui = Ui::detect();
    if !force {
        crate::art::print(&ui, art::Mood::Thinking, false);
    }
    let activity = crate::runtime::Activity::new();
    let report = run_with_interrupt(dream::run_once(
        &settings,
        &activity,
        dream::Trigger::Manual { force },
        true,
    ))
    .await?;
    crate::tools::cleanup_temp_files();
    match report.status {
        dream::Status::Completed => {
            let records = tn("dream.plural.records", report.turns as u64, &[]);
            let sessions = tn("dream.plural.sessions", report.sessions as u64, &[]);
            let model_calls = tn("dream.plural.model_calls", report.model_calls as u64, &[]);
            let tool_calls = tn("dream.plural.tool_calls", report.tool_calls as u64, &[]);
            println!(
                "\n{}",
                tr(
                    "dream.cli.completed",
                    &[
                        ("run_id", &report.run_id),
                        ("records", &records),
                        ("sessions", &sessions),
                        ("model_calls", &model_calls),
                        ("tool_calls", &tool_calls),
                    ]
                )
            );
            Ok(OK)
        }
        dream::Status::Skipped => {
            println!(
                "{}",
                tr(
                    "dream.cli.skipped",
                    &[("reason", &dream::localize_reason(&report.reason))]
                )
            );
            Ok(OK)
        }
        dream::Status::Cancelled => bail!(
            "{}",
            tr("dream.cli.cancelled", &[("reason", &report.reason)])
        ),
        dream::Status::Failed => bail!("{}", tr("dream.cli.failed", &[("reason", &report.reason)])),
    }
}

fn workspace_command(action: &str) -> Result<i32> {
    let settings = settings()?;
    match action {
        "init" => {
            let created = agent::prepare(&settings)?;
            if created.created.is_empty() {
                crate::ux::line(t("workspace.already_init"));
            } else {
                crate::ux::line(tr(
                    "workspace.created",
                    &[("items", &created.created.join(", "))],
                ));
            }
            workspace_status(&settings)?;
        }
        _ => {
            agent::prepare(&settings)?;
            workspace_status(&settings)?;
        }
    }
    Ok(OK)
}

fn workspace_status(settings: &agent::Settings) -> Result<()> {
    let out = crate::ux::line;
    let col = [
        t("workspace.row.workspace"),
        t("workspace.row.sessions"),
        t("workspace.row.state"),
        t("workspace.row.dreaming"),
        t("workspace.row.sessions_count"),
    ]
    .iter()
    .map(|text| crate::ux::display_width(text))
    .max()
    .unwrap_or(12)
    .max(12);
    out(format!(
        "{} {}",
        crate::ux::pad_right(&t("workspace.row.workspace"), col),
        settings.workspace.display()
    ));
    out(format!(
        "{} {}",
        crate::ux::pad_right(&t("workspace.row.sessions"), col),
        settings.sessions.display()
    ));
    out(format!(
        "{} {}",
        crate::ux::pad_right(&t("workspace.row.state"), col),
        settings.home.display()
    ));
    for mode in [agent::Mode::Awake, agent::Mode::Dreaming] {
        let context =
            crate::workspace::build_system_prompt(&settings.workspace, mode, &settings.context)?;
        let mode_label = match mode {
            agent::Mode::Awake => t("workspace.mode.awake"),
            agent::Mode::Dreaming => t("workspace.mode.dreaming"),
        };
        out(format!(
            "\n{}",
            tr(
                "workspace.context_header",
                &[
                    ("mode", &mode_label),
                    ("tokens", &context.estimated_tokens),
                    ("budget", &settings.context.core_token_budget),
                ]
            )
        ));
        for document in &context.documents {
            let state = if document.omitted {
                t("workspace.doc.omitted")
            } else if document.truncated {
                t("workspace.doc.truncated")
            } else {
                t("workspace.doc.ok")
            };
            out(format!(
                "  {} {:>8} B  {}",
                crate::ux::pad_right(&document.name, 12),
                document.bytes,
                state
            ));
        }
        out(format!(
            "  {} {}",
            crate::ux::pad_right(&t("workspace.row.skills"), 12),
            tn("workspace.skills_entries", context.skills as u64, &[])
        ));
    }
    let checkpoint = dream::load(&settings.home)?;
    let records = crate::session::list(&settings.sessions)?;
    let bytes: u64 = records.iter().map(|entry| entry.bytes).sum();
    let dream_state = if settings.dream.enabled {
        t("common.enabled")
    } else {
        t("common.disabled")
    };
    out(format!(
        "\n{} {}",
        crate::ux::pad_right(&t("workspace.row.dreaming"), col),
        tr(
            "workspace.dream_summary",
            &[
                ("state", &dream_state),
                ("interval", &settings.dream.interval_secs),
                ("idle", &settings.dream.idle_secs),
            ]
        )
    ));
    let last_success = if checkpoint.last_success_ms == 0 {
        t("common.never")
    } else {
        crate::runtime::format_utc(checkpoint.last_success_ms)
    };
    let last_status = if checkpoint.last_status.is_empty() {
        "-".to_owned()
    } else {
        checkpoint.last_status.clone()
    };
    out(format!(
        "  {}",
        tr(
            "workspace.last_row",
            &[("success", &last_success), ("status", &last_status)]
        )
    ));
    let next_due = if checkpoint.last_attempt_ms == 0 {
        t("workspace.next_due_immediately")
    } else {
        crate::runtime::format_utc(dream::next_due_ms(
            &checkpoint,
            settings.dream.interval_secs,
        ))
    };
    out(format!(
        "  {}",
        tr("workspace.next_due_row", &[("when", &next_due)])
    ));
    out(format!(
        "  {}",
        tr(
            "workspace.positions_row",
            &[
                ("count", &checkpoint.positions.len()),
                ("now", &crate::runtime::format_utc(crate::runtime::now_ms())),
            ]
        )
    ));
    let sess_records = tn("workspace.plural.records", records.len() as u64, &[]);
    out(format!(
        "{} {}",
        crate::ux::pad_right(&t("workspace.row.sessions_count"), col),
        tr(
            "workspace.sessions_summary",
            &[("records", &sess_records), ("bytes", &bytes)]
        )
    ));
    Ok(())
}

fn quarantine_command(action: &str, name: Option<&str>, force: bool) -> Result<i32> {
    match action {
        "list" => ilink::quarantine_list()?,
        "show" => ilink::quarantine_show(name.with_context(|| t("quarantine.err.missing_name"))?)?,
        "discard" => {
            ilink::quarantine_discard(name.with_context(|| t("quarantine.err.missing_name"))?)?
        }
        "retry" => ilink::quarantine_retry(
            name.with_context(|| t("quarantine.err.missing_name"))?,
            force,
        )?,
        other => bail!(
            "{}",
            tr("cli.err.quarantine_unknown", &[("action", &other)])
        ),
    }
    Ok(OK)
}

/// Detailed help for one topic.
pub fn help_text(topic: Option<&str>) -> String {
    const TOPICS: &[&str] = &[
        "setup",
        "status",
        "doctor",
        "config",
        "auth",
        "chat",
        "serve",
        "service",
        "logs",
        "update",
        "uninstall",
        "dream",
        "quarantine",
    ];
    let key = match topic {
        None => "help.main".to_owned(),
        Some(name) if TOPICS.contains(&name) => format!("help.{name}"),
        Some(other) => {
            return format!(
                "{}\n\n{}",
                i18n::tr("help.no_topic", &[("topic", &other)]),
                i18n::t("help.main").trim_end()
            );
        }
    };
    let text = if key == "help.setup" {
        i18n::tr(&key, &[("code", &NEEDS_SETUP)])
    } else {
        i18n::t(&key)
    };
    if key == "help.config" {
        return format!("{}\n\n{}\n", text.trim_end(), i18n::t("web.help"));
    }
    format!("{}\n", text.trim_end())
}

/// The compact identity line used by scripts and the installer.
pub fn identity() -> String {
    format!("nico {VERSION}")
}

/// Unused-parameter guard kept for symmetry with `state`: the runtime record is
/// what `status` reads, and this makes the dependency explicit in tests.
#[allow(dead_code)]
fn runtime_record_path(home: &std::path::Path) -> PathBuf {
    state::path(home)
}

/// Kept for the art module's mood selection in non-interactive contexts.
#[allow(dead_code)]
fn mood_for(configured: bool, error: bool) -> art::Mood {
    if error {
        art::Mood::Oops
    } else if configured {
        art::Mood::Ready
    } else {
        art::Mood::Sleeping
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Command> {
        parse(args.iter().map(|arg| arg.to_string()).collect())
    }

    #[test]
    fn bare_invocation_prints_help() {
        assert!(matches!(parse_args(&[]).unwrap(), Command::Help(None)));
        assert!(matches!(
            parse_args(&["--help"]).unwrap(),
            Command::Help(None)
        ));
        assert!(matches!(parse_args(&["-V"]).unwrap(), Command::Version));
        assert_eq!(identity(), format!("nico {VERSION}"));
    }

    #[test]
    fn legacy_commands_still_parse() {
        assert!(matches!(
            parse_args(&["workspace", "init"]).unwrap(),
            Command::Workspace { action } if action == "init"
        ));
        assert!(matches!(
            parse_args(&["dream", "--force"]).unwrap(),
            Command::Dream { force: true }
        ));
        assert!(matches!(
            parse_args(&["auth", "deepseek"]).unwrap(),
            Command::Auth { target } if target == "deepseek"
        ));
        assert!(matches!(
            parse_args(&["chat", "demo", "hello", "there"]).unwrap(),
            Command::Chat { session, message: Some(message) }
                if session == "demo" && message == "hello there"
        ));
        assert!(matches!(
            parse_args(&["quarantine", "retry", "abc", "--force-unsafe"]).unwrap(),
            Command::Quarantine { action, name: Some(name), force: true }
                if action == "retry" && name == "abc"
        ));
        assert!(matches!(parse_args(&["serve"]).unwrap(), Command::Serve));
    }

    #[test]
    fn new_commands_parse_their_options() {
        assert!(matches!(
            parse_args(&["setup", "--workspace", "/srv/nico", "--terminal-only"]).unwrap(),
            Command::Setup(options)
                if options.workspace.as_deref() == Some("/srv/nico") && options.terminal_only
        ));
        assert!(matches!(
            parse_args(&["status", "--json"]).unwrap(),
            Command::Status { json: true }
        ));
        assert!(matches!(
            parse_args(&["doctor", "--network", "--json"]).unwrap(),
            Command::Doctor {
                network: true,
                json: true
            }
        ));
        assert!(matches!(
            parse_args(&["logs", "--follow", "--lines", "200"]).unwrap(),
            Command::Logs {
                follow: true,
                lines: 200
            }
        ));
        assert!(matches!(
            parse_args(&["update", "--check"]).unwrap(),
            Command::Update(options) if options.check && !options.yes
        ));
        assert!(matches!(
            parse_args(&["uninstall", "--purge", "--yes"]).unwrap(),
            Command::Uninstall(options) if options.purge && options.yes
        ));
        assert!(matches!(
            parse_args(&["config", "set", "dream.enabled", "false"]).unwrap(),
            Command::ConfigSet(values) if values == [("dream.enabled".into(), "false".into())]
        ));
        assert!(matches!(
            parse_args(&["config", "get", "provider"]).unwrap(),
            Command::ConfigGet(key) if key == "provider"
        ));
        assert!(matches!(
            parse_args(&["config", "path"]).unwrap(),
            Command::ConfigPath
        ));
    }

    #[test]
    fn bad_input_is_a_usage_error_not_a_panic() {
        assert!(parse_args(&["nonsense"]).is_err());
        assert!(parse_args(&["config", "set", "provider"]).is_err());
        assert!(parse_args(&["lod", "x"]).is_err());
        assert!(parse_args(&["workspace", "frobnicate"]).is_err());
    }

    #[test]
    fn flags_are_removed_from_their_position() {
        let mut args: Vec<String> = ["--lines", "10", "extra"]
            .iter()
            .map(|arg| arg.to_string())
            .collect();
        assert_eq!(
            take_value(&mut args, &["--lines"]).unwrap().as_deref(),
            Some("10")
        );
        assert_eq!(args, vec!["extra".to_owned()]);
        assert!(take_value(&mut args, &["--lines"]).unwrap().is_none());
    }

    #[test]
    fn help_covers_every_command() {
        for topic in [
            None,
            Some("setup"),
            Some("status"),
            Some("doctor"),
            Some("config"),
            Some("auth"),
            Some("chat"),
            Some("serve"),
            Some("service"),
            Some("logs"),
            Some("update"),
            Some("uninstall"),
            Some("dream"),
            Some("quarantine"),
        ] {
            let text = help_text(topic);
            assert!(!text.is_empty(), "{topic:?}");
            assert!(!text.contains("no help"), "{topic:?}");
        }
    }
}
