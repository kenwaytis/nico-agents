//! The command line.
//!
//! The parser is written by hand, like the rest of the runtime: the command set
//! is small and stable, and every option is documented in one place. `nico` and
//! `nico-agents` are the same binary; the old command names keep working
//! (`workspace`, `quarantine`, `auth <provider>`, `chat <session> <message>`),
//! because v0.1 and v0.2 deployments must not break on upgrade.

use crate::{
    agent, art,
    auth::{self},
    config::Config,
    configure, doctor, dream,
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

const USAGE: &str = "\
nico — a little agent with a long memory

Usage: nico <command> [options]

Commands:
  setup                 Configure Nico: workspace, model, channel, service
  status                Show whether Nico is running and what it is doing
  doctor                Check the installation and configuration
  config                Show the configuration (also: path, edit, get, set)
  auth                  Manage credentials (deepseek, openai, ilink, status)
  chat                  Talk to Nico in the terminal
  serve                 Run the WeChat receiver in the foreground
  start|stop|restart    Control the background service
  logs                  Show the service log (--follow, --lines N)
  service               Install, enable, disable or remove the service
  update                Update to the latest release (--check, --yes)
  uninstall             Remove the program, keeping your data (--purge)
  dream                 Run one Dreaming pass now (--force)
  workspace             Show or initialize the workspace (compatibility)
  quarantine            Inspect messages with an uncertain outcome

Global options:
  -h, --help            Show this help (also `nico <command> --help`)
  -V, --version         Show the version
      --no-color        Never colour the output
      --ascii           Plain ASCII output (no Unicode art)
      --json            Machine-readable output (status, doctor)

Docs and issues: https://github.com/kenwaytis/nico-agents
";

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
    ConfigSet(String, String),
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
                            .context("usage: nico config get <key>")?,
                    ))
                }
                Some("set") => {
                    args.remove(0);
                    let key = args.first().cloned().context(
                        "usage: nico config set <key> <value>   (see `nico config` for keys)",
                    )?;
                    let value = args.get(1).cloned().context(
                        "usage: nico config set <key> <value>   (see `nico config` for keys)",
                    )?;
                    Ok(Command::ConfigSet(key, value))
                }
                Some(other) => bail!(
                    "unknown config command `{other}`; usage: nico config [path|edit|get <key>|set <key> <value>]"
                ),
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
                    .context("--lines needs a number")?
                    .clamp(1, 10_000),
                None => 40,
            };
            Ok(Command::Logs { follow, lines })
        }
        "update" => {
            if help {
                return Ok(Command::Help(Some("update".into())));
            }
            Ok(Command::Update(update::Options {
                check: take_flag(&mut args, &["--check"]),
                version: take_value(&mut args, &["--version", "--to"])?,
                yes: take_flag(&mut args, &["--yes", "-y"]),
            }))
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
                bail!("unexpected argument `{extra}`; usage: nico dream [--force]");
            }
            Ok(Command::Dream { force })
        }
        "workspace" => {
            let action = args.first().cloned().unwrap_or_else(|| "status".to_owned());
            match action.as_str() {
                "init" | "status" => Ok(Command::Workspace { action }),
                other => bail!(
                    "unknown workspace command `{other}`; usage: nico workspace [init|status]"
                ),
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
        other => bail!("unknown command `{other}`\n\nRun `nico --help` to see the commands."),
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
        bail!("{} needs a value", names[0]);
    }
    Ok(None)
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
    let json_hint = argv.iter().any(|arg| arg == "--json");
    let command = match parse(argv) {
        Ok(command) => command,
        Err(error) => {
            crate::ux::error(format!("{}: {error}", ui.fail("error")));
            return Ok(USAGE_CODE);
        }
    };
    let machine = json_hint && matches!(command, Command::Status { .. } | Command::Doctor { .. });
    let ui = if machine { Ui::plain() } else { ui };
    let result = run(command, ui.clone()).await;
    match result {
        Ok(code) => Ok(code),
        Err(error) => {
            crate::ux::error(format!(
                "{}: {}",
                ui.fail("error"),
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
        Command::ConfigSet(key, value) => {
            let path = configure::set(&key, &value)?;
            crate::ux::line(format!(
                "{} {key} updated in {}",
                ui.ok("Saved:"),
                path.display()
            ));
            if running_service() {
                crate::ux::line(format!(
                    "  {}",
                    ui.warn("A background service is running with the old configuration.")
                ));
                crate::ux::line(format!(
                    "  {}",
                    ui.dim("Restart it to apply the change: `nico restart`")
                ));
            }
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
            other => bail!(
                "unknown service action `{other}`; usage: nico service \
                 [install|uninstall|enable|disable|start|stop|restart|status|logs]"
            ),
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
    match service::availability() {
        service::Availability::Systemd => Ok(()),
        service::Availability::Unsupported(reason) => {
            bail!("{reason}\nForeground alternative: `nico serve`")
        }
    }
}

fn service_install(ui: &Ui) -> Result<i32> {
    check_systemd()?;
    let installation = service::Installation::detect(install::binary_path()?)?;
    let path = service::install(&installation, service::StartMode::No)?;
    crate::ux::line(format!("{} {}", ui.ok("Installed"), path.display()));
    if service::is_active().unwrap_or(false) {
        crate::ux::line(format!(
            "  {}",
            ui.dim("Running; it will also start at boot.")
        ));
    } else {
        crate::ux::line(format!(
            "  {}",
            ui.dim("Start it with `nico start`; it will also start at boot.")
        ));
    }
    Ok(OK)
}

fn service_uninstall(ui: &Ui) -> Result<i32> {
    check_systemd()?;
    if service::status()?.is_none() {
        crate::ux::line(format!(
            "  {}",
            ui.dim("No unit installed; nothing to remove.")
        ));
        return Ok(OK);
    }
    service::stop()?;
    service::disable()?;
    if service::remove_unit()? {
        service::daemon_reload()?;
        crate::ux::line(ui.ok("Service unit removed").to_string());
    }
    Ok(OK)
}

fn service_action(ui: &Ui, action: &str) -> Result<i32> {
    check_systemd()?;
    if service::status()?.is_none() {
        bail!(
            "the service is not installed; run `nico service install` first \
             (or use `nico serve` in the foreground)"
        );
    }
    match action {
        "start" => {
            // A foreground receiver already owns the channel lock; starting the
            // unit would only make systemd spawn a process that exits at once.
            if let Some(pid) = foreground_receiver_pid() {
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&format!(
                        "a foreground receiver is already running (pid {pid})"
                    ))
                ));
                crate::ux::line(format!(
                    "  {}",
                    ui.dim("Stop it first, or use `nico serve` without the service.")
                ));
                return Ok(FAILURE);
            }
            service::start()?;
            crate::ux::line(ui.ok("Service started").to_string());
            crate::ux::line(format!(
                "  {}",
                ui.dim("Watch it with `nico logs --follow`.")
            ));
        }
        "stop" => {
            service::stop()?;
            crate::ux::line(
                ui.ok("Service stopped (memory and sessions are untouched)")
                    .to_string(),
            );
            if let Some(pid) = foreground_receiver_pid() {
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&format!(
                        "a foreground receiver (pid {pid}) is still running; systemd does not manage it"
                    ))
                ));
            }
        }
        "restart" => {
            if let Some(pid) = foreground_receiver_pid() {
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&format!(
                        "a foreground receiver (pid {pid}) is still running and holds the channel lock"
                    ))
                ));
            }
            service::restart()?;
            crate::ux::line(ui.ok("Service restarted").to_string());
        }
        "enable" => {
            service::enable()?;
            crate::ux::line(ui.ok("Enabled at boot").to_string());
        }
        "disable" => {
            service::disable()?;
            crate::ux::line(ui.ok("Disabled at boot").to_string());
        }
        other => bail!("unknown service action `{other}`"),
    }
    Ok(OK)
}

fn service_status(ui: &Ui) -> Result<i32> {
    check_systemd()?;
    match service::status()? {
        None => {
            crate::ux::line(format!("  {}", ui.dim("No unit installed.")));
            Ok(2)
        }
        Some(status) => {
            crate::ux::line(format!(
                "  {} {} ({}/{}) pid {}",
                ui.dim("service"),
                status.active_state,
                status.active_state,
                status.sub_state,
                status.main_pid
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
            let row = |name: &str, state: &str, hint: &str| {
                let value = if state.is_empty() {
                    ui.dim(&format!("missing — {hint}"))
                } else {
                    ui.ok(state)
                };
                ui.row(name, &value, 10)
            };
            crate::ux::line(format!("  {}", ui.title("Nico credentials")));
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
            crate::ux::line(row("Model", &model_state, &format!("nico auth {provider}")));
            let wechat = if auth::ilink_present() {
                "Bound · owner recorded"
            } else {
                ""
            };
            crate::ux::line(row("WeChat", wechat, "nico auth ilink"));
            crate::ux::line("");
            Ok(OK)
        }
        other => {
            bail!("unknown auth target `{other}`; usage: nico auth [deepseek|openai|ilink|status]")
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
            bail!("interrupted");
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
            crate::ux::line(format!("  {}", ui.dim("Goodbye.")));
            Ok(OK)
        }
        None => {
            let mut text = String::new();
            io::stdin().take(32 * 1024 + 1).read_to_string(&mut text)?;
            if text.trim().is_empty() {
                bail!("no message: pass it as an argument or on stdin");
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
    let secret = auth::prepare().context(
        "WeChat is not configured; run `nico setup` or `nico auth ilink` \
         (for a terminal-only setup use `nico chat`)",
    )?;
    // A second receiver is not a failure to retry: it exits with a dedicated code
    // that the generated unit lists in `RestartPreventExitStatus=`, so two
    // instances can never turn into a restart loop.
    let lock = match ilink::try_acquire_receiver_lock(&secret)? {
        Some(lock) => lock,
        None => {
            let ui = Ui::detect();
            crate::ux::error(format!(
                "{} another Nico receiver is already running for this credential store",
                ui.warn("not started:")
            ));
            crate::ux::error(format!(
                "  {}",
                ui.dim(
                    "Stop the other instance first (`nico stop`, or the foreground `nico serve`)."
                )
            ));
            return Ok(service::ALREADY_RUNNING_EXIT);
        }
    };
    let endpoint = Endpoint::from_private_store_with(secret, &lock).context(
        "WeChat is not configured; run `nico setup` or `nico auth ilink` \
         (for a terminal-only setup use `nico chat`)",
    )?;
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
            println!(
                "\nDreaming {} completed: {} records from {} conversation(s); {} model calls, {} tool calls.",
                report.run_id, report.turns, report.sessions, report.model_calls, report.tool_calls
            );
            Ok(OK)
        }
        dream::Status::Skipped => {
            println!("Dreaming skipped: {}", report.reason);
            Ok(OK)
        }
        dream::Status::Cancelled => bail!("Dreaming was cancelled: {}", report.reason),
        dream::Status::Failed => bail!("Dreaming failed: {}", report.reason),
    }
}

fn workspace_command(action: &str) -> Result<i32> {
    let settings = settings()?;
    match action {
        "init" => {
            let created = agent::prepare(&settings)?;
            if created.created.is_empty() {
                crate::ux::line("Workspace already initialized; nothing created.");
            } else {
                crate::ux::line(format!("Created: {}", created.created.join(", ")));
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
    out(format!("workspace   {}", settings.workspace.display()));
    out(format!("sessions    {}", settings.sessions.display()));
    out(format!("state       {}", settings.home.display()));
    for mode in [agent::Mode::Awake, agent::Mode::Dreaming] {
        let context =
            crate::workspace::build_system_prompt(&settings.workspace, mode, &settings.context)?;
        out(format!(
            "\n{} context: ~{} tokens of {} budget",
            mode.as_str(),
            context.estimated_tokens,
            settings.context.core_token_budget
        ));
        for document in &context.documents {
            let state = if document.omitted {
                "not loaded"
            } else if document.truncated {
                "truncated"
            } else {
                "ok"
            };
            out(format!(
                "  {:<12} {:>8} B  {}",
                document.name, document.bytes, state
            ));
        }
        out(format!("  skills       {:>8} entries", context.skills));
    }
    let checkpoint = dream::load(&settings.home)?;
    let records = crate::session::list(&settings.sessions)?;
    let bytes: u64 = records.iter().map(|entry| entry.bytes).sum();
    out(format!(
        "\ndreaming    {} (every {} s, idle {} s)",
        if settings.dream.enabled {
            "enabled"
        } else {
            "disabled"
        },
        settings.dream.interval_secs,
        settings.dream.idle_secs
    ));
    out(format!(
        "  last success {}   last status {}",
        if checkpoint.last_success_ms == 0 {
            "never".to_owned()
        } else {
            crate::runtime::format_utc(checkpoint.last_success_ms)
        },
        if checkpoint.last_status.is_empty() {
            "-"
        } else {
            &checkpoint.last_status
        }
    ));
    out(format!(
        "  next due     {}",
        if checkpoint.last_attempt_ms == 0 {
            "immediately (no run recorded yet)".to_owned()
        } else {
            crate::runtime::format_utc(dream::next_due_ms(
                &checkpoint,
                settings.dream.interval_secs,
            ))
        }
    ));
    out(format!(
        "  positions    {} (now {})",
        checkpoint.positions.len(),
        crate::runtime::format_utc(crate::runtime::now_ms())
    ));
    out(format!(
        "sessions     {} record(s), {bytes} bytes",
        records.len()
    ));
    Ok(())
}

fn quarantine_command(action: &str, name: Option<&str>, force: bool) -> Result<i32> {
    match action {
        "list" => ilink::quarantine_list()?,
        "show" => ilink::quarantine_show(name.context("missing quarantine name")?)?,
        "discard" => ilink::quarantine_discard(name.context("missing quarantine name")?)?,
        "retry" => ilink::quarantine_retry(name.context("missing quarantine name")?, force)?,
        other => bail!(
            "unknown quarantine action `{other}`; usage: nico quarantine \
             [list|show|discard|retry] [name] [--force-unsafe]"
        ),
    }
    Ok(OK)
}

/// Detailed help for one topic.
pub fn help_text(topic: Option<&str>) -> String {
    match topic {
        None => USAGE.to_owned(),
        Some("setup") => format!(
            "nico setup — configure Nico for the first time\n\n\
             Steps: workspace, model provider and credentials, WeChat or terminal,\n\
             Dreaming, background service, review.\n\n\
             Options:\n\
             \x20 --workspace <dir>   use this workspace\n\
             \x20 --provider <name>   deepseek or openai\n\
             \x20 --model <name>      model name\n\
             \x20 --terminal-only     do not configure WeChat\n\
             \x20 --no-service        configure but do not install the service\n\
             \x20 --no-dream          leave Dreaming disabled\n\
             \x20 -h, --help          show this help\n\n\
             Without a terminal, setup prints what is configured and exits ({NEEDS_SETUP}).\n\
             Ctrl-C is safe: everything already written is kept.\n"
        ),
        Some("status") => "nico status — what Nico is doing\n\n\
             Sources: systemd for the service, the runtime record for the receive\n\
             loop, the credential store for authentication, the Dreaming checkpoint\n\
             and run lock for Dreaming.\n\n\
             Exit codes: 0 running, 1 attention needed, 2 not installed.\n"
            .to_owned(),
        Some("doctor") => "nico doctor — check the installation\n\n\
             Options:\n\
             \x20 --network   also send one small model request (uses quota)\n\
             \x20 --json      machine-readable output\n\n\
             Exit codes: 0 healthy, 1 problems found, 2 unusable configuration.\n"
            .to_owned(),
        Some("config") => "nico config — show and change the configuration\n\n\
             nico config                     show effective values and paths\n\
             nico config path                print the configuration file path\n\
             nico config edit                open it in $EDITOR\n\
             nico config get <key>           print one effective value\n\
             nico config set <key> <value>   validate and save one value\n\n\
             Edits rewrite only the affected key; comments and unknown keys stay.\n\
             Keys: provider, model, reasoning_effort, timeout_secs, home, workspace,\n\
             sessions, allow_write, deepseek_base, openai_base, openai_auth_base,\n\
             context.*, dream.* (see `nico config` for the full list).\n"
            .to_owned(),
        Some("auth") => "nico auth — manage credentials\n\n\
             nico auth deepseek   store a DeepSeek API key (hidden input)\n\
             nico auth openai     sign in to a ChatGPT subscription (device code)\n\
             nico auth ilink      scan a WeChat QR code; the scanner becomes owner\n\
             nico auth status     show which credentials exist\n\n\
             Credentials live in a private directory outside the workspace.\n"
            .to_owned(),
        Some("chat") => "nico chat — talk to Nico in the terminal\n\n\
             nico chat                     interactive session (name: terminal)\n\
             nico chat <session>           interactive, named session\n\
             nico chat <session> <text>    one message, streamed answer\n\
             echo <text> | nico chat <s>   read one message from stdin\n"
            .to_owned(),
        Some("serve") => "nico serve — run the WeChat receiver in the foreground\n\n\
             Requires WeChat authorization (`nico auth ilink`). Stops on SIGTERM or\n\
             Ctrl-C. Journald-friendly: no art, no colour, no spinner.\n\
             For a background service use `nico service install && nico start`.\n"
            .to_owned(),
        Some("service") => "nico service — background service lifecycle\n\n\
             nico service install     write the systemd unit for this user\n\
             nico service enable      start at boot\n\
             nico service start       start now (alias: nico start)\n\
             nico service stop        stop now (alias: nico stop)\n\
             nico service restart     restart (alias: nico restart)\n\
             nico service uninstall   stop, disable and remove the unit\n\
             nico service status      systemd state\n\
             nico service logs        recent journal entries (alias: nico logs)\n\n\
             A non-root user service needs lingering to run without a login session:\n\
             `loginctl enable-linger $USER`.\n"
            .to_owned(),
        Some("logs") => "nico logs — service log\n\n\
             nico logs                last 40 lines\n\
             nico logs --lines 200    more history\n\
             nico logs --follow       follow new lines\n"
            .to_owned(),
        Some("update") => "nico update — update to the latest stable release\n\n\
             Downloads the release for this platform, checks it against the\n\
             published SHA256SUMS, verifies the new binary runs, keeps the previous\n\
             one, and restarts the service if it was running.\n\n\
             Options:\n\
             \x20 --check             report whether an update exists\n\
             \x20 --version <tag>     install one specific release\n\
             \x20 --yes               do not ask for confirmation\n\n\
             Updating never touches the workspace, credentials or memories.\n\
             A binary installed with cargo or a package manager is not replaced.\n"
            .to_string(),
        Some("uninstall") => "nico uninstall — remove the program\n\n\
             Removes the service unit, the binary and the `nico-agents` link.\n\
             Keeps the configuration, credentials, workspace and memories.\n\n\
             Options:\n\
             \x20 --purge   also delete the data directories (asks for `delete`)\n\
             \x20 --yes     do not ask for confirmation\n"
            .to_owned(),
        Some("dream") => "nico dream — run one Dreaming pass now\n\n\
             nico dream            consolidate experience added since the last run\n\
             nico dream --force    run even when there is nothing new\n"
            .to_owned(),
        Some("quarantine") => "nico quarantine — messages with an uncertain outcome\n\n\
             nico quarantine list                     pending records\n\
             nico quarantine show <name>              full record (JSON)\n\
             nico quarantine discard <name>           delete a record\n\
             nico quarantine retry <name> [--force-unsafe]\n"
            .to_owned(),
        Some(other) => format!("no help for `{other}`\n\n{USAGE}"),
    }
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
            Command::ConfigSet(key, value) if key == "dream.enabled" && value == "false"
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
