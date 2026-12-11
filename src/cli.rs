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
    install, models, paths, service, setup, skills, state, status, uninstall, update,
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
    Compact {
        session: Option<String>,
        status: bool,
        json: bool,
    },
    Models {
        provider: Option<String>,
        refresh: bool,
        all: bool,
        json: bool,
    },
    Model(ModelCommand),
    Effort(EffortCommand),
    Task {
        action: String,
        session: Option<String>,
        json: bool,
    },
    Workspace {
        action: String,
    },
    Quarantine {
        action: String,
        name: Option<String>,
        force: bool,
    },
    Skills(SkillsCommand),
}

/// `nico model`: inspect and change the model a role uses.
#[derive(Debug)]
pub enum ModelCommand {
    Show {
        role: Option<String>,
        json: bool,
    },
    Set {
        target: String,
        effort: Option<String>,
        role: Option<String>,
    },
    /// Restore inheritance from Awake (Dreaming and Compaction).
    Inherit {
        role: Option<String>,
    },
}

/// `nico effort`: inspect and change a role's reasoning effort.
#[derive(Debug)]
pub enum EffortCommand {
    Show { role: Option<String>, json: bool },
    Set { level: String, role: Option<String> },
}

#[derive(Debug)]
pub enum SkillsCommand {
    List {
        json: bool,
    },
    Show {
        name: String,
        source: Option<String>,
        json: bool,
    },
    Validate {
        name: Option<String>,
        source: Option<String>,
        json: bool,
    },
    Install {
        path: String,
        enable: bool,
    },
    Enable {
        name: String,
        source: Option<String>,
    },
    Disable {
        name: String,
        source: Option<String>,
    },
    Remove {
        name: String,
        source: Option<String>,
        yes: bool,
    },
    Migrate {
        name: Option<String>,
        apply: bool,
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
        "compact" => {
            if help {
                return Ok(Command::Help(Some("compact".into())));
            }
            let status = take_flag(&mut args, &["--status"]);
            let json = take_flag(&mut args, &["--json"]);
            let session = take_value(&mut args, &["--session", "-s"])?
                .or_else(|| (!args.is_empty()).then(|| args.remove(0)));
            if let Some(extra) = args.first() {
                bail!("{}", tr("cli.err.compact_extra", &[("arg", extra)]));
            }
            Ok(Command::Compact {
                session,
                status,
                json,
            })
        }
        "models" => {
            if help {
                return Ok(Command::Help(Some("models".into())));
            }
            let refresh = take_flag(&mut args, &["--refresh", "-r"]);
            let all = take_flag(&mut args, &["--all", "-a"]);
            let json = take_flag(&mut args, &["--json"]);
            let provider = take_value(&mut args, &["--provider", "-p"])?;
            if let Some(p) = &provider
                && !matches!(p.as_str(), "deepseek" | "openai")
            {
                bail!("{}", tr("cli.err.models_provider", &[("provider", p)]));
            }
            if let Some(extra) = args.first() {
                bail!("{}", tr("cli.err.models_extra", &[("arg", extra)]));
            }
            Ok(Command::Models {
                provider,
                refresh,
                all,
                json,
            })
        }
        "model" => {
            if help {
                return Ok(Command::Help(Some("model".into())));
            }
            let role = take_value(&mut args, &["--role", "-r"])?;
            let effort = take_value(&mut args, &["--effort", "-e"])?;
            let json = take_flag(&mut args, &["--json"]);
            let action = args.first().cloned();
            match action.as_deref() {
                None => Ok(Command::Model(ModelCommand::Show { role, json })),
                Some("set") => {
                    args.remove(0);
                    let Some(target) = args
                        .first()
                        .cloned()
                        .filter(|target| !target.trim().is_empty())
                    else {
                        bail!("{}", t("cli.err.model_usage"));
                    };
                    args.remove(0);
                    if let Some(extra) = args.first() {
                        bail!("{}", tr("cli.err.model_extra", &[("arg", extra)]));
                    }
                    Ok(Command::Model(ModelCommand::Set {
                        target,
                        effort,
                        role,
                    }))
                }
                Some("inherit") => {
                    args.remove(0);
                    if let Some(extra) = args.first() {
                        bail!("{}", tr("cli.err.model_extra", &[("arg", extra)]));
                    }
                    Ok(Command::Model(ModelCommand::Inherit { role }))
                }
                Some(other) => bail!("{}", tr("cli.err.model_unknown", &[("action", &other)])),
            }
        }
        "effort" => {
            if help {
                return Ok(Command::Help(Some("effort".into())));
            }
            let role = take_value(&mut args, &["--role", "-r"])?;
            let json = take_flag(&mut args, &["--json"]);
            let level = args.first().cloned();
            if args.len() > 1 {
                bail!("{}", tr("cli.err.effort_extra", &[("arg", &args[1])]));
            }
            match level {
                None => Ok(Command::Effort(EffortCommand::Show { role, json })),
                Some(level) => Ok(Command::Effort(EffortCommand::Set { level, role })),
            }
        }
        "task" => {
            if help {
                return Ok(Command::Help(Some("task".into())));
            }
            let json = take_flag(&mut args, &["--json"]);
            let action = if args.is_empty() {
                "status".to_owned()
            } else {
                args.remove(0)
            };
            let session = take_value(&mut args, &["--session", "-s"])?
                .or_else(|| (!args.is_empty()).then(|| args.remove(0)));
            if let Some(extra) = args.first() {
                bail!("{}", tr("cli.err.task_extra", &[("arg", extra)]));
            }
            match action.as_str() {
                "status" | "cancel" => Ok(Command::Task {
                    action,
                    session,
                    json,
                }),
                other => bail!("{}", tr("cli.err.task_unknown", &[("action", &other)])),
            }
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
        "skills" | "skill" => {
            if help {
                return Ok(Command::Help(Some("skills".into())));
            }
            let action = if args.is_empty() {
                "list".to_owned()
            } else {
                args.remove(0)
            };
            match action.as_str() {
                "list" | "ls" => {
                    let json = take_flag(&mut args, &["--json"]);
                    if let Some(extra) = args.first() {
                        bail!("{}", tr("cli.err.skills_extra", &[("arg", extra)]));
                    }
                    Ok(Command::Skills(SkillsCommand::List { json }))
                }
                "show" => {
                    let json = take_flag(&mut args, &["--json"]);
                    let source = take_value(&mut args, &["--source", "-s"])?;
                    let name = args
                        .first()
                        .cloned()
                        .with_context(|| t("cli.err.skills_missing_name"))?;
                    if args.len() > 1 {
                        bail!("{}", tr("cli.err.skills_extra", &[("arg", &args[1])]));
                    }
                    Ok(Command::Skills(SkillsCommand::Show { name, source, json }))
                }
                "validate" | "check" => {
                    let json = take_flag(&mut args, &["--json"]);
                    let source = take_value(&mut args, &["--source", "-s"])?;
                    let name = args.first().cloned();
                    if args.len() > 1 {
                        bail!("{}", tr("cli.err.skills_extra", &[("arg", &args[1])]));
                    }
                    Ok(Command::Skills(SkillsCommand::Validate {
                        name,
                        source,
                        json,
                    }))
                }
                "install" => {
                    let enable = take_flag(&mut args, &["--enable"]);
                    let path = args
                        .first()
                        .cloned()
                        .with_context(|| t("cli.err.skills_install_usage"))?;
                    if args.len() > 1 {
                        bail!("{}", tr("cli.err.skills_extra", &[("arg", &args[1])]));
                    }
                    Ok(Command::Skills(SkillsCommand::Install { path, enable }))
                }
                "enable" => {
                    let source = take_value(&mut args, &["--source", "-s"])?;
                    let name = args
                        .first()
                        .cloned()
                        .with_context(|| t("cli.err.skills_missing_name"))?;
                    if args.len() > 1 {
                        bail!("{}", tr("cli.err.skills_extra", &[("arg", &args[1])]));
                    }
                    Ok(Command::Skills(SkillsCommand::Enable { name, source }))
                }
                "disable" => {
                    let source = take_value(&mut args, &["--source", "-s"])?;
                    let name = args
                        .first()
                        .cloned()
                        .with_context(|| t("cli.err.skills_missing_name"))?;
                    if args.len() > 1 {
                        bail!("{}", tr("cli.err.skills_extra", &[("arg", &args[1])]));
                    }
                    Ok(Command::Skills(SkillsCommand::Disable { name, source }))
                }
                "remove" | "rm" => {
                    let source = take_value(&mut args, &["--source", "-s"])?;
                    let yes = take_flag(&mut args, &["--yes", "-y"]);
                    let name = args
                        .first()
                        .cloned()
                        .with_context(|| t("cli.err.skills_missing_name"))?;
                    if args.len() > 1 {
                        bail!("{}", tr("cli.err.skills_extra", &[("arg", &args[1])]));
                    }
                    Ok(Command::Skills(SkillsCommand::Remove { name, source, yes }))
                }
                "migrate" => {
                    let apply = take_flag(&mut args, &["--apply"]);
                    let _dry_run = take_flag(&mut args, &["--dry-run"]);
                    let name = args.first().cloned();
                    if args.len() > 1 {
                        bail!("{}", tr("cli.err.skills_extra", &[("arg", &args[1])]));
                    }
                    Ok(Command::Skills(SkillsCommand::Migrate { name, apply }))
                }
                other => bail!("{}", tr("cli.err.skills_unknown", &[("action", &other)])),
            }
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
    let machine = json_hint
        && matches!(
            command,
            Command::Status { .. }
                | Command::Doctor { .. }
                | Command::Compact { .. }
                | Command::Models { .. }
                | Command::Task { .. }
                | Command::Skills(
                    SkillsCommand::List { .. }
                        | SkillsCommand::Show { .. }
                        | SkillsCommand::Validate { .. }
                )
        );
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
            for (key, _) in &values {
                report_config_change(&ui, key, &path, i18n::key("config.saved"));
            }
            // Best-effort refresh when switching provider, model, or endpoint so
            // dynamic capabilities are ready immediately without failing offline edits.
            let triggers_refresh = values.iter().any(|(k, _)| {
                matches!(
                    k.as_str(),
                    "provider"
                        | "model"
                        | "deepseek_base"
                        | "openai_base"
                        | "dream.provider"
                        | "dream.model"
                        | "context.compaction.provider"
                        | "context.compaction.model"
                )
            });
            if triggers_refresh && let Ok(current) = settings() {
                let awake = current.awake_model();
                models::refresh_best_effort(&current, &awake.provider, Some(&awake.model)).await;
                let dream = current.dream_model();
                if dream.provider != awake.provider || dream.model != awake.model {
                    models::refresh_best_effort(&current, &dream.provider, Some(&dream.model))
                        .await;
                }
                let comp = current.compaction_model(agent::Mode::Awake);
                if comp.provider != awake.provider || comp.model != awake.model {
                    models::refresh_best_effort(&current, &comp.provider, Some(&comp.model)).await;
                }
            }
            if !release_only && running_service() {
                crate::ux::line(format!("  {}", ui.warn(&t("config.service_old"))));
                crate::ux::line(format!("  {}", ui.dim(&t("config.service_restart"))));
            }
            Ok(OK)
        }
        Command::ConfigUnset(key) => {
            let unsettable = crate::release_source::Source::from_key(&key).is_some()
                || matches!(
                    key.as_str(),
                    "skills.extra_dirs"
                        | "context.window_tokens"
                        | "models.cache_ttl_secs"
                        | "context.compaction.provider"
                        | "context.compaction.model"
                        | "context.compaction.reasoning_effort"
                        | "dream.provider"
                        | "dream.model"
                        | "dream.reasoning_effort"
                        | "dream.interval_secs"
                        | "dream.timeout_secs"
                        | "dream.max_model_calls"
                        | "dream.max_tool_calls"
                        | "dream.experience_bytes"
                );
            if !unsettable {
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
        Command::Compact {
            session,
            status,
            json,
        } => compact_command(&ui, session.as_deref(), status, json).await,
        Command::Models {
            provider,
            refresh,
            all,
            json,
        } => models_command(&ui, provider.as_deref(), refresh, all, json).await,
        Command::Model(sub) => model_command(&ui, sub).await,
        Command::Effort(sub) => effort_command(&ui, sub).await,
        Command::Task {
            action,
            session,
            json,
        } => task_command(&ui, &action, session.as_deref(), json),
        Command::Workspace { action } => workspace_command(&action),
        Command::Quarantine {
            action,
            name,
            force,
        } => quarantine_command(&action, name.as_deref(), force),
        Command::Skills(sub) => skills_command(&ui, sub),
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
            if let Ok(current) = settings() {
                models::refresh_best_effort(&current, "deepseek", None).await;
            }
            Ok(OK)
        }
        "openai" => {
            crate::openai::login().await?;
            if let Ok(current) = settings() {
                models::refresh_best_effort(&current, "openai", None).await;
            }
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
    let mut settings = settings()?;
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
            // `/model` and `/effort` are handled here, without a model call and
            // without touching the session document; the same commands work over
            // WeChat through `ilink`.
            let runtime = crate::modelctl::Runtime::new();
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
                if let Some(reply) = runtime.handle(&mut settings, text).await {
                    println!();
                    for line in reply.lines() {
                        crate::ux::line(line.to_owned());
                    }
                    println!();
                    continue;
                }
                if let Err(error) = runtime.reload(&mut settings) {
                    crate::ux::line(format!("  {}", ui.warn(&setup::one_line(&error))));
                }
                if text == "/compact" {
                    match crate::compaction::compact_session_manual(
                        &settings,
                        &settings.sessions,
                        session,
                    )
                    .await
                    {
                        Ok(outcome) => {
                            crate::ux::line(format!(
                                "  {}",
                                ui.ok(&tr(
                                    "compact.done",
                                    &[
                                        ("session", &session),
                                        ("before", &outcome.tokens_before),
                                        ("after", &outcome.tokens_after),
                                        ("count", &outcome.compacted_messages),
                                    ]
                                ))
                            ));
                        }
                        Err(error) => {
                            crate::ux::line(format!("  {}", ui.fail(&setup::one_line(&error))));
                        }
                    }
                    continue;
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
            println!("\n{}", dream::format_cli_completed(&report));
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
        let context = crate::workspace::build_system_prompt_with_skills(
            &settings.workspace,
            Some(&settings.home),
            &settings.skills.extra_dirs,
            mode,
            &settings.context,
        )?;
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
    let daily = crate::lifecycle::load(&settings.home).unwrap_or_default();
    let now = crate::runtime::now_ms();
    let next_rot = crate::lifecycle::next_rotation_ms(&settings.dream, &daily, now).unwrap_or(now);
    let next_due = settings
        .dream
        .resolved_timezone()
        .map(|tz| tz.format_local_short(next_rot))
        .unwrap_or_else(|_| crate::runtime::format_utc(next_rot));
    out(format!(
        "\n{} {}",
        crate::ux::pad_right(&t("workspace.row.dreaming"), col),
        tr(
            "workspace.dream_summary",
            &[
                ("state", &dream_state),
                ("schedule", &settings.dream.schedule),
                ("timezone", &settings.dream.timezone),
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

async fn compact_command(
    ui: &Ui,
    session_opt: Option<&str>,
    status_only: bool,
    json_out: bool,
) -> Result<i32> {
    let settings = settings()?;
    crate::tools::check_execution_policy(settings.allow_write)?;
    let daily = crate::lifecycle::load(&settings.home).unwrap_or_default();
    let session_id = match session_opt {
        Some(s) => {
            crate::session::validate_name(s)?;
            s.to_owned()
        }
        None => daily
            .primary_active_session()
            .map(str::to_owned)
            .or_else(|| {
                crate::session::list(&settings.sessions)
                    .ok()
                    .and_then(|mut list| {
                        list.sort_by_key(|a| std::cmp::Reverse(a.modified_ms));
                        list.first()
                            .and_then(|e| e.name.strip_suffix(".jsonl").map(str::to_owned))
                    })
            })
            .unwrap_or_else(|| "terminal".to_owned()),
    };

    let caps = crate::models::resolve_capabilities_offline(
        &settings,
        &settings.provider,
        &settings.model,
        true,
        crate::runtime::now_ms(),
    );
    let thresholds = crate::context::compute_thresholds(&caps, &settings.context);

    if status_only {
        let idx = crate::session::read_index_readonly(&settings.sessions, &session_id)
            .unwrap_or_default();
        let active_tokens = if idx.last_input_tokens > 0 {
            idx.last_input_tokens as usize
        } else {
            idx.active_tokens_est
        };
        if json_out {
            let payload = serde_json::json!({
                "session": session_id,
                "window_tokens": caps.context_window_tokens,
                "window_source": caps.window_source.as_str(),
                "trigger_tokens": thresholds.trigger_tokens,
                "target_tokens": thresholds.target_tokens,
                "active_tokens": active_tokens,
                "compactions": idx.compaction_count,
                "compaction_enabled": settings.context.compaction.enabled,
                "threshold": settings.context.compaction.threshold,
                "target_ratio": settings.context.compaction.target_ratio,
            });
            println!("{}", serde_json::to_string_pretty(&payload)?);
            return Ok(OK);
        }
        crate::ux::line(tr(
            "compact.status",
            &[
                ("session", &session_id),
                ("used", &active_tokens),
                ("window", &caps.context_window_tokens),
                ("trigger", &thresholds.trigger_tokens),
                ("count", &idx.compaction_count),
            ],
        ));
        return Ok(OK);
    }

    let outcome = run_with_interrupt(crate::compaction::compact_session_manual(
        &settings,
        &settings.sessions,
        &session_id,
    ))
    .await?;
    if json_out {
        let payload = serde_json::json!({
            "session": session_id,
            "tokens_before": outcome.tokens_before,
            "tokens_after": outcome.tokens_after,
            "compacted_messages": outcome.compacted_messages,
            "compaction_seq": outcome.record.seq,
            "model": format!("{}/{}", outcome.record.provider, outcome.record.model),
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        crate::ux::line(ui.ok(&tr(
            "compact.done",
            &[
                ("session", &session_id),
                ("before", &outcome.tokens_before),
                ("after", &outcome.tokens_after),
                ("count", &outcome.compacted_messages),
            ],
        )));
    }
    Ok(OK)
}

async fn models_command(
    ui: &Ui,
    provider_filter: Option<&str>,
    force_refresh: bool,
    show_all: bool,
    json_out: bool,
) -> Result<i32> {
    let settings = settings()?;
    let target_providers: Vec<String> = match provider_filter {
        Some(p) => vec![p.to_owned()],
        None => {
            let mut list = models::configured_providers(&settings);
            for candidate in ["deepseek", "openai"] {
                if !list.iter().any(|p| p == candidate)
                    && (models::provider_has_credentials(&settings, candidate)
                        || models::cache_path(&settings.home, candidate).is_file())
                {
                    list.push(candidate.to_owned());
                }
            }
            list
        }
    };

    let mut views = Vec::with_capacity(target_providers.len());
    let mut had_force_error = false;
    for provider in &target_providers {
        if force_refresh {
            let spinner = if json_out {
                None
            } else {
                Some(crate::ux::Spinner::start(
                    ui,
                    &tr("models.spinner.refreshing", &[("provider", provider)]),
                ))
            };
            let result = models::refresh_provider(&settings, provider, true).await;
            if let Some(s) = spinner {
                s.stop();
            }
            match result {
                Ok(view) => views.push(view),
                Err(err) => {
                    had_force_error = true;
                    let insp = models::inspect_provider_offline(
                        &settings,
                        provider,
                        crate::runtime::now_ms(),
                    );
                    let err_line = setup::one_line(&err);
                    let (fetched_at_ms, list, source) = match insp.cache {
                        Some(c)
                            if c.has_valid_models()
                                && insp.status != models::CacheStatus::ScopeMismatch =>
                        {
                            (Some(c.fetched_at_ms), c.models, "cached")
                        }
                        _ => (None, Vec::new(), "none"),
                    };
                    views.push(models::ProviderCatalogView {
                        provider: provider.clone(),
                        endpoint: insp.endpoint,
                        cache_status: insp.status,
                        fetched_at_ms,
                        refreshed: false,
                        refresh_error: Some(err_line),
                        models: list,
                        source,
                    });
                }
            }
        } else {
            let now = crate::runtime::now_ms();
            let insp = models::inspect_provider_offline(&settings, provider, now);
            let should_fetch = insp.status != models::CacheStatus::Fresh
                && models::provider_has_credentials(&settings, provider);
            if should_fetch {
                let view = models::refresh_provider(&settings, provider, false)
                    .await
                    .unwrap_or_else(|err| {
                        let err_line = setup::one_line(&err);
                        models::ProviderCatalogView {
                            provider: provider.clone(),
                            endpoint: insp.endpoint.clone(),
                            cache_status: insp.status.clone(),
                            fetched_at_ms: insp.cache.as_ref().map(|c| c.fetched_at_ms),
                            refreshed: false,
                            refresh_error: Some(err_line),
                            models: insp
                                .cache
                                .as_ref()
                                .map(|c| c.models.clone())
                                .unwrap_or_default(),
                            source: if insp
                                .cache
                                .as_ref()
                                .is_some_and(models::ProviderCatalogCache::has_valid_models)
                            {
                                "cached"
                            } else {
                                "none"
                            },
                        }
                    });
                views.push(view);
            } else {
                let (fetched_at_ms, list, source) = match insp.cache {
                    Some(c)
                        if c.has_valid_models()
                            && insp.status != models::CacheStatus::ScopeMismatch =>
                    {
                        let src = if insp.status == models::CacheStatus::Fresh {
                            "provider"
                        } else {
                            "cached"
                        };
                        (Some(c.fetched_at_ms), c.models, src)
                    }
                    _ => (None, Vec::new(), "none"),
                };
                views.push(models::ProviderCatalogView {
                    provider: provider.clone(),
                    endpoint: insp.endpoint,
                    cache_status: insp.status,
                    fetched_at_ms,
                    refreshed: false,
                    refresh_error: None,
                    models: list,
                    source,
                });
            }
        }
    }

    let now = crate::runtime::now_ms();
    let awake_choice = settings.awake_model();
    let dream_choice = settings.dream_model();
    let comp_choice = settings.compaction_model(agent::Mode::Awake);
    let awake_caps = models::resolve_capabilities_offline(
        &settings,
        &awake_choice.provider,
        &awake_choice.model,
        true,
        now,
    );
    let dream_caps = models::resolve_capabilities_offline(
        &settings,
        &dream_choice.provider,
        &dream_choice.model,
        dream_choice.provider == awake_choice.provider && dream_choice.model == awake_choice.model,
        now,
    );
    let comp_caps = models::resolve_capabilities_offline(
        &settings,
        &comp_choice.provider,
        &comp_choice.model,
        comp_choice.provider == awake_choice.provider && comp_choice.model == awake_choice.model,
        now,
    );

    if json_out {
        let providers_json: Vec<serde_json::Value> = views
            .iter()
            .map(|view| {
                let filtered: Vec<serde_json::Value> = view
                    .models
                    .iter()
                    .filter(|m| {
                        show_all
                            || m.availability != models::ModelAvailability::Hidden
                            || (view.provider == awake_choice.provider
                                && m.id.eq_ignore_ascii_case(&awake_choice.model))
                    })
                    .map(models::CatalogModelEntry::to_json)
                    .collect();
                serde_json::json!({
                    "provider": view.provider,
                    "endpoint": view.endpoint,
                    "cache_status": view.cache_status.as_str(),
                    "source": view.source,
                    "fetched_at_ms": view.fetched_at_ms,
                    "refreshed": view.refreshed,
                    "refresh_error": view.refresh_error,
                    "models": filtered,
                })
            })
            .collect();
        let payload = serde_json::json!({
            "active": {
                "awake": awake_caps.to_json(),
                "dreaming": dream_caps.to_json(),
                "compaction": comp_caps.to_json(),
            },
            "providers": providers_json,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(if had_force_error { FAILURE } else { OK });
    }

    crate::ux::line("");
    crate::ux::line(format!("  {}", ui.title(&t("models.title"))));
    crate::ux::line("");
    crate::ux::line(format!(
        "  {}  {}/{}  {} tokens ({})",
        ui.dim(&t("models.active.awake")),
        awake_caps.provider,
        awake_caps.model,
        awake_caps.context_window_tokens,
        awake_caps.window_source.as_str()
    ));
    if dream_caps.provider != awake_caps.provider || dream_caps.model != awake_caps.model {
        crate::ux::line(format!(
            "  {}  {}/{}  {} tokens ({})",
            ui.dim(&t("models.active.dreaming")),
            dream_caps.provider,
            dream_caps.model,
            dream_caps.context_window_tokens,
            dream_caps.window_source.as_str()
        ));
    }
    if comp_caps.provider != awake_caps.provider || comp_caps.model != awake_caps.model {
        crate::ux::line(format!(
            "  {}  {}/{}  {} tokens ({})",
            ui.dim(&t("models.active.compaction")),
            comp_caps.provider,
            comp_caps.model,
            comp_caps.context_window_tokens,
            comp_caps.window_source.as_str()
        ));
    }

    for view in &views {
        crate::ux::line("");
        let fetched = view
            .fetched_at_ms
            .map(crate::runtime::format_utc)
            .unwrap_or_else(|| t("common.never"));
        crate::ux::line(format!(
            "  {}  {}",
            ui.bold(&status::provider_name_localized(&view.provider)),
            ui.dim(&tr(
                "models.provider_meta",
                &[
                    ("source", &view.source),
                    ("status", &view.cache_status.as_str()),
                    ("updated", &fetched),
                ]
            ))
        ));
        if let Some(err) = &view.refresh_error {
            crate::ux::line(format!(
                "  {}",
                ui.warn(&tr("models.refresh_failed", &[("error", err)]))
            ));
        }
        let visible: Vec<&models::CatalogModelEntry> = view
            .models
            .iter()
            .filter(|m| {
                show_all
                    || m.availability != models::ModelAvailability::Hidden
                    || (view.provider == awake_choice.provider
                        && m.id.eq_ignore_ascii_case(&awake_choice.model))
            })
            .collect();
        if visible.is_empty() {
            crate::ux::line(format!("    {}", ui.dim(&t("models.empty"))));
            continue;
        }
        let id_col = visible
            .iter()
            .map(|m| crate::ux::display_width(&m.id))
            .max()
            .unwrap_or(16)
            .clamp(16, 32);
        for m in visible {
            let is_active = view.provider == awake_choice.provider
                && m.id.eq_ignore_ascii_case(&awake_choice.model);
            let marker = if is_active {
                ui.accent(Accent::Green, "*")
            } else {
                " ".to_owned()
            };
            let mut details = Vec::new();
            if let Some(name) = &m.display_name
                && !name.eq_ignore_ascii_case(&m.id)
            {
                details.push(name.clone());
            }
            match (m.context_window_tokens, m.effective_context_window_tokens) {
                (Some(cw), Some(ew)) if ew != cw => {
                    details.push(format!("{cw} tokens (eff {ew})"));
                }
                (Some(cw), _) => details.push(format!("{cw} tokens")),
                (None, _) => details.push(t("models.unknown_ctx")),
            }
            if let Some(out) = m.max_output_tokens {
                details.push(format!("out {out}"));
            }
            if let Some(mods) = &m.input_modalities
                && !mods.is_empty()
            {
                details.push(mods.join("+"));
            }
            if let Some(efforts) = &m.reasoning_efforts
                && !efforts.is_empty()
            {
                let effort_str = match &m.default_reasoning_effort {
                    Some(def) => format!("effort: {} (default {def})", efforts.join("/")),
                    None => format!("effort: {}", efforts.join("/")),
                };
                details.push(effort_str);
            }
            if m.availability == models::ModelAvailability::Hidden {
                details.push("hidden".to_owned());
            } else if m.availability == models::ModelAvailability::Unavailable {
                details.push("unavailable".to_owned());
            }
            crate::ux::line(format!(
                "  {marker} {}  {}",
                crate::ux::pad_right(&m.id, id_col),
                ui.dim(&details.join(" · "))
            ));
        }
    }
    crate::ux::line("");
    Ok(if had_force_error { FAILURE } else { OK })
}

fn parse_role(role: Option<&str>) -> Result<crate::modelctl::Role> {
    match role {
        None => Ok(crate::modelctl::Role::Awake),
        Some(text) => crate::modelctl::Role::parse(text)
            .with_context(|| tr("cli.err.role", &[("role", &text)])),
    }
}

/// Prints one role's reasoning-effort state, including any diagnosis.
fn print_effort(ui: &Ui, settings: &agent::Settings, role: crate::modelctl::Role) {
    for line in crate::modelctl::render_effort(ui, settings, Some(role)) {
        crate::ux::line(line);
    }
    if running_service() {
        crate::ux::line(format!("  {}", ui.dim(&t("model.note.service"))));
    }
}

/// Prints one role's selection (or all of them), including any diagnosis.
fn print_selection(ui: &Ui, settings: &agent::Settings, role: crate::modelctl::Role) {
    for line in crate::modelctl::render_summary(ui, settings, Some(role)) {
        crate::ux::line(line);
    }
    if running_service() {
        crate::ux::line(format!("  {}", ui.dim(&t("model.note.service"))));
    }
}

fn selections_json(
    settings: &agent::Settings,
    role: Option<crate::modelctl::Role>,
) -> serde_json::Value {
    let states: Vec<crate::modelctl::RoleState> = match role {
        Some(role) => vec![crate::modelctl::state(settings, role)],
        None => crate::modelctl::states(settings),
    };
    let mut roles = serde_json::Map::new();
    for state in states {
        roles.insert(
            state.role.as_str().to_owned(),
            crate::modelctl::state_json(&state),
        );
    }
    serde_json::json!({ "roles": roles })
}

async fn pick_model(
    ui: &Ui,
    terminal: &crate::prompt::Terminal,
    settings: &agent::Settings,
    role: crate::modelctl::Role,
) -> Result<i32> {
    terminal.blank();
    terminal.say(ui.title(&tr("model.pick_title", &[("role", &role.label())])));
    let state = crate::modelctl::state(settings, role);
    let picked = crate::modelctl::choose(
        terminal,
        settings,
        crate::modelctl::PickerRequest {
            role,
            provider: None,
            model: &state.model,
            effort: &state.resolution.configured,
            effort_inherited: state.effort_inherited,
            inherit_allowed: role != crate::modelctl::Role::Awake,
            model_fixed: false,
        },
    )
    .await?;
    match picked {
        None => {
            crate::modelctl::inherit(role)?;
        }
        Some(selection) => {
            if !models::provider_has_credentials(settings, &selection.provider) {
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&tr(
                        "model.warn.no_credentials",
                        &[("provider", &selection.provider)]
                    ))
                ));
            }
            crate::modelctl::apply(&selection)?;
            models::refresh_best_effort(settings, &selection.provider, Some(&selection.model))
                .await;
        }
    }
    terminal.blank();
    let refreshed = crate::cli::settings()?;
    print_selection(ui, &refreshed, role);
    Ok(OK)
}

async fn model_command(ui: &Ui, sub: ModelCommand) -> Result<i32> {
    let terminal = crate::prompt::Terminal::detect(ui.clone());
    match sub {
        ModelCommand::Show { role, json } => {
            let base = settings()?;
            let requested = role.clone();
            let role = parse_role(role.as_deref())?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&selections_json(
                        &base,
                        requested.as_deref().map(|_| role)
                    ))?
                );
                return Ok(OK);
            }
            if terminal.is_interactive() {
                return pick_model(ui, &terminal, &base, role).await;
            }
            // Without `--role`, show the whole picture: Awake, Dreaming and Compaction.
            let show = if requested.is_some() {
                Some(role)
            } else {
                None
            };
            for line in crate::modelctl::render_summary(ui, &base, show) {
                crate::ux::line(line);
            }
            Ok(OK)
        }
        ModelCommand::Set {
            target,
            effort,
            role,
        } => {
            let base = settings()?;
            let role = parse_role(role.as_deref())?;
            let current = crate::modelctl::choice_for(&base, role);
            let (provider, model) = crate::modelctl::parse_target(&target, &current.provider)?;
            let edit = match &effort {
                None => crate::modelctl::EffortEdit::Keep,
                Some(level) => {
                    let level = crate::effort::validate_syntax(level)?;
                    let caps = crate::modelctl::caps_for(&base, role, &provider, &model);
                    crate::modelctl::check_level(&provider, &model, &caps, &level)?;
                    crate::modelctl::EffortEdit::Set(level)
                }
            };
            crate::modelctl::apply(&crate::modelctl::Selection {
                role,
                provider: provider.clone(),
                model: model.clone(),
                effort: edit,
            })?;
            if !models::provider_has_credentials(&base, &provider) {
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&tr("model.warn.no_credentials", &[("provider", &provider)]))
                ));
            }
            models::refresh_best_effort(&base, &provider, Some(&model)).await;
            let refreshed = settings()?;
            print_selection(ui, &refreshed, role);
            Ok(OK)
        }
        ModelCommand::Inherit { role } => {
            let role = parse_role(role.as_deref())?;
            crate::modelctl::inherit(role)?;
            let refreshed = settings()?;
            print_selection(ui, &refreshed, role);
            Ok(OK)
        }
    }
}

async fn effort_command(ui: &Ui, sub: EffortCommand) -> Result<i32> {
    let terminal = crate::prompt::Terminal::detect(ui.clone());
    match sub {
        EffortCommand::Show { role, json } => {
            let base = settings()?;
            let requested = role.clone();
            let role = parse_role(role.as_deref())?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&selections_json(
                        &base,
                        requested.as_deref().map(|_| role)
                    ))?
                );
                return Ok(OK);
            }
            if terminal.is_interactive() {
                let state = crate::modelctl::state(&base, role);
                terminal.blank();
                terminal.say(ui.title(&tr("effort.pick_title", &[("role", &role.label())])));
                let edit = crate::modelctl::ask_effort(
                    &terminal,
                    ui,
                    &state.provider,
                    &state.model,
                    &state.caps,
                    &state.resolution.configured,
                )?;
                if let crate::modelctl::EffortEdit::Set(level) = edit {
                    crate::modelctl::apply_effort(role, &level)?;
                }
                let refreshed = settings()?;
                terminal.blank();
                print_effort(ui, &refreshed, role);
                return Ok(OK);
            }
            for line in crate::modelctl::render_effort(ui, &base, Some(role)) {
                crate::ux::line(line);
            }
            Ok(OK)
        }
        EffortCommand::Set { level, role } => {
            let base = settings()?;
            let role = parse_role(role.as_deref())?;
            let state = crate::modelctl::state(&base, role);
            crate::modelctl::check_level(&state.provider, &state.model, &state.caps, &level)?;
            crate::modelctl::apply_effort(role, &level)?;
            let refreshed = settings()?;
            print_effort(ui, &refreshed, role);
            Ok(OK)
        }
    }
}

fn task_command(ui: &Ui, action: &str, session_opt: Option<&str>, json_out: bool) -> Result<i32> {
    let settings = settings()?;
    match action {
        "cancel" => {
            let cancelled = crate::task::request_cancel(&settings.home, session_opt)?;
            if json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "cancelled": cancelled.is_some(),
                        "session": cancelled,
                    }))?
                );
                return Ok(OK);
            }
            match cancelled {
                Some(sid) => {
                    crate::ux::line(ui.ok(&tr("task.cancel.requested", &[("session", &sid)])));
                }
                None => {
                    crate::ux::line(format!("  {}", ui.dim(&t("task.cancel.none"))));
                }
            }
            Ok(OK)
        }
        _ => {
            let tasks = match session_opt {
                Some(sid) => {
                    crate::session::validate_name(sid)?;
                    crate::task::load(&settings.home, sid)?
                        .into_iter()
                        .collect::<Vec<_>>()
                }
                None => crate::task::list_all(&settings.home)?,
            };
            if json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "tasks": tasks.iter().map(crate::task::TaskRecord::to_json).collect::<Vec<_>>(),
                    }))?
                );
                return Ok(OK);
            }
            crate::ux::line("");
            crate::ux::line(format!("  {}", ui.title(&t("task.status.title"))));
            crate::ux::line("");
            if tasks.is_empty() {
                crate::ux::line(format!("  {}", ui.dim(&t("task.status.empty"))));
                crate::ux::line("");
                return Ok(OK);
            }
            for task in tasks.iter().take(10) {
                let phase = task.phase.as_str();
                crate::ux::line(format!(
                    "  {}  [{}]  model={} tool={} compact={}",
                    task.session_id, phase, task.model_calls, task.tool_calls, task.compactions
                ));
                if !task.user_prompt_preview.is_empty() {
                    crate::ux::line(format!("    {}", ui.dim(&task.user_prompt_preview)));
                }
                if let Some(reason) = &task.blocked_reason {
                    crate::ux::line(format!("    {}", ui.warn(reason)));
                }
            }
            crate::ux::line("");
            Ok(OK)
        }
    }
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

fn skills_source_label(source: &skills::SkillSource) -> String {
    match source.kind {
        skills::SourceKind::Managed => t("skills.source.managed"),
        skills::SourceKind::Imported => t("skills.source.imported"),
        skills::SourceKind::Extra(_) => {
            tr("skills.source.extra", &[("path", &source.root.display())])
        }
    }
}

fn skills_status_label(ui: &Ui, skill: &skills::DiscoveredSkill) -> String {
    match &skill.status {
        skills::SkillStatus::Enabled => {
            if skill.is_legacy() {
                ui.warn(&t("skills.status.enabled_legacy"))
            } else if !skill.shadows.is_empty() {
                ui.warn(&tr(
                    "skills.status.enabled_shadows",
                    &[("sources", &skill.shadows.join(", "))],
                ))
            } else {
                ui.ok(&t("skills.status.enabled"))
            }
        }
        skills::SkillStatus::Disabled => ui.dim(&t("skills.status.disabled")),
        skills::SkillStatus::ConflictShadowed { by_source } => {
            ui.warn(&tr("skills.status.conflict", &[("source", by_source)]))
        }
        skills::SkillStatus::Invalid => ui.fail(&t("skills.status.invalid")),
    }
}

fn skill_to_json(skill: &skills::DiscoveredSkill) -> serde_json::Value {
    let issues: Vec<serde_json::Value> = skill
        .issues
        .iter()
        .map(|i| {
            serde_json::json!({
                "severity": match i.severity {
                    skills::Severity::Error => "error",
                    skills::Severity::Warning => "warning",
                },
                "code": i.code,
                "message": i.message,
            })
        })
        .collect();
    serde_json::json!({
        "name": skill.name,
        "description": skill.description,
        "source": skill.source.id(),
        "source_kind": skill.source.kind_name(),
        "read_only": skill.source.is_read_only(),
        "format": skill.format.as_str(),
        "status": skill.status.code(),
        "enabled": skill.enabled,
        "shadows": skill.shadows,
        "path": skill.skill_file,
        "prompt_path": skill.prompt_path,
        "license": skill.metadata.as_ref().and_then(|m| m.license.clone()),
        "compatibility": skill.metadata.as_ref().and_then(|m| m.compatibility.clone()),
        "allowed_tools": skill.metadata.as_ref().map(|m| m.allowed_tools.clone()).unwrap_or_default(),
        "metadata": skill.metadata.as_ref().map(|m| m.metadata.clone()).unwrap_or_default(),
        "extra_fields": skill.metadata.as_ref().map(|m| m.extra_fields.clone()).unwrap_or_default(),
        "resources": {
            "scripts": skill.resources.scripts,
            "references": skill.resources.references,
            "assets": skill.resources.assets,
            "changelog": skill.resources.has_changelog,
        },
        "issues": issues,
    })
}

fn skills_command(ui: &Ui, sub: SkillsCommand) -> Result<i32> {
    let settings = settings()?;
    match sub {
        SkillsCommand::List { json } => {
            let catalog = skills::discover(
                &settings.workspace,
                &settings.home,
                &settings.skills.extra_dirs,
            )?;
            if json {
                let payload = serde_json::json!({
                    "skills": catalog.skills.iter().map(skill_to_json).collect::<Vec<_>>(),
                    "conflicts": catalog.conflicts.iter().map(|c| serde_json::json!({
                        "name": c.name,
                        "winner_source": c.winner_source,
                        "winner_path": c.winner_path,
                        "shadowed_source": c.shadowed_source,
                        "shadowed_path": c.shadowed_path,
                    })).collect::<Vec<_>>(),
                    "archived_managed": catalog.archived_managed,
                    "source_warnings": catalog.source_warnings.iter().map(|w| serde_json::json!({
                        "source": w.source_id,
                        "path": w.path,
                        "message": w.message,
                    })).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
                return Ok(OK);
            }
            crate::ux::line("");
            crate::ux::line(format!("  {}", ui.title(&t("skills.list.title"))));
            crate::ux::line("");
            if catalog.skills.is_empty() {
                crate::ux::line(format!("  {}", ui.dim(&t("skills.list.empty"))));
                crate::ux::line("");
                return Ok(OK);
            }
            let name_col = catalog
                .skills
                .iter()
                .map(|s| crate::ux::display_width(&s.name))
                .max()
                .unwrap_or(12)
                .clamp(12, 32);
            for skill in &catalog.skills {
                let status = skills_status_label(ui, skill);
                let src = skills_source_label(&skill.source);
                let desc = skills::one_line_description(&skill.description);
                let short_desc: String = if desc.chars().count() > 72 {
                    format!("{}…", desc.chars().take(71).collect::<String>())
                } else {
                    desc
                };
                crate::ux::line(format!(
                    "  {}  [{}]  {}",
                    crate::ux::pad_right(&skill.name, name_col),
                    src,
                    status
                ));
                if !short_desc.is_empty() {
                    crate::ux::line(format!("    {}", ui.dim(&short_desc)));
                }
            }
            if !catalog.conflicts.is_empty() {
                crate::ux::line("");
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&tn(
                        "skills.list.conflicts",
                        catalog.conflicts.len() as u64,
                        &[],
                    ))
                ));
            }
            if !catalog.archived_managed.is_empty() {
                crate::ux::line("");
                crate::ux::line(format!(
                    "  {}",
                    ui.dim(&tr(
                        "skills.list.archived",
                        &[("names", &catalog.archived_managed.join(", "))],
                    ))
                ));
            }
            for warn in &catalog.source_warnings {
                crate::ux::line(format!("  {}", ui.warn(&warn.message)));
            }
            crate::ux::line("");
            Ok(OK)
        }
        SkillsCommand::Show { name, source, json } => {
            let catalog = skills::discover(
                &settings.workspace,
                &settings.home,
                &settings.skills.extra_dirs,
            )?;
            let skill = skills::resolve_single(&catalog, &name, source.as_deref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&skill_to_json(skill))?);
                return Ok(OK);
            }
            let labels = [
                t("skills.show.name"),
                t("skills.show.source"),
                t("skills.show.status"),
                t("skills.show.format"),
                t("skills.show.path"),
                t("skills.show.description"),
                t("skills.show.license"),
                t("skills.show.compatibility"),
                t("skills.show.allowed_tools"),
                t("skills.show.metadata"),
                t("skills.show.extra_fields"),
                t("skills.show.resources"),
            ];
            let col = labels
                .iter()
                .map(|s| crate::ux::display_width(s))
                .max()
                .unwrap_or(14)
                .max(14);
            crate::ux::line("");
            crate::ux::line(format!("  {}", ui.title(&skill.name)));
            crate::ux::line("");
            crate::ux::line(ui.row(&t("skills.show.name"), &skill.name, col));
            crate::ux::line(ui.row(
                &t("skills.show.source"),
                &skills_source_label(&skill.source),
                col,
            ));
            crate::ux::line(ui.row(
                &t("skills.show.status"),
                &skills_status_label(ui, skill),
                col,
            ));
            crate::ux::line(ui.row(&t("skills.show.format"), skill.format.as_str(), col));
            crate::ux::line(ui.row(
                &t("skills.show.path"),
                &skill.skill_file.display().to_string(),
                col,
            ));
            if !skill.description.is_empty() {
                crate::ux::line(ui.row(
                    &t("skills.show.description"),
                    &skills::one_line_description(&skill.description),
                    col,
                ));
            }
            if let Some(meta) = &skill.metadata {
                if let Some(lic) = &meta.license {
                    crate::ux::line(ui.row(&t("skills.show.license"), lic, col));
                }
                if let Some(compat) = &meta.compatibility {
                    crate::ux::line(ui.row(&t("skills.show.compatibility"), compat, col));
                }
                if let Some(raw) = &meta.allowed_tools_raw {
                    crate::ux::line(ui.row(
                        &t("skills.show.allowed_tools"),
                        &format!("{raw} ({})", t("skills.show.allowed_tools_note")),
                        col,
                    ));
                }
                if !meta.metadata.is_empty() {
                    let pairs: Vec<String> = meta
                        .metadata
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect();
                    crate::ux::line(ui.row(&t("skills.show.metadata"), &pairs.join(", "), col));
                }
                if !meta.extra_fields.is_empty() {
                    let keys: Vec<&str> = meta.extra_fields.keys().map(String::as_str).collect();
                    crate::ux::line(ui.row(&t("skills.show.extra_fields"), &keys.join(", "), col));
                }
            }
            let mut res_parts = Vec::new();
            if !skill.resources.scripts.is_empty() {
                res_parts.push(format!("scripts({})", skill.resources.scripts.len()));
            }
            if !skill.resources.references.is_empty() {
                res_parts.push(format!("references({})", skill.resources.references.len()));
            }
            if !skill.resources.assets.is_empty() {
                res_parts.push(format!("assets({})", skill.resources.assets.len()));
            }
            if skill.resources.has_changelog {
                res_parts.push("CHANGELOG.md".to_owned());
            }
            if !res_parts.is_empty() {
                crate::ux::line(ui.row(&t("skills.show.resources"), &res_parts.join(", "), col));
            }
            if !skill.issues.is_empty() {
                crate::ux::line("");
                for issue in &skill.issues {
                    let rendered = match issue.severity {
                        skills::Severity::Error => ui.fail(&issue.message),
                        skills::Severity::Warning => ui.warn(&issue.message),
                    };
                    crate::ux::line(format!("  {rendered}"));
                }
            }
            crate::ux::line("");
            Ok(OK)
        }
        SkillsCommand::Validate { name, source, json } => {
            let catalog = skills::discover(
                &settings.workspace,
                &settings.home,
                &settings.skills.extra_dirs,
            )?;
            let selected: Vec<&skills::DiscoveredSkill> = match name.as_deref() {
                Some(name) => vec![skills::resolve_single(&catalog, name, source.as_deref())?],
                None => catalog
                    .skills
                    .iter()
                    .filter(|s| {
                        source
                            .as_deref()
                            .map(|sel| s.source.matches_selector(sel))
                            .unwrap_or(true)
                    })
                    .collect(),
            };
            let errors: usize = selected
                .iter()
                .map(|s| {
                    s.issues
                        .iter()
                        .filter(|i| i.severity == skills::Severity::Error)
                        .count()
                })
                .sum();
            let warnings: usize = selected
                .iter()
                .map(|s| {
                    s.issues
                        .iter()
                        .filter(|i| i.severity == skills::Severity::Warning)
                        .count()
                })
                .sum();
            if json {
                let payload = serde_json::json!({
                    "checked": selected.len(),
                    "errors": errors,
                    "warnings": warnings,
                    "skills": selected.iter().map(|s| skill_to_json(s)).collect::<Vec<_>>(),
                    "source_warnings": catalog.source_warnings.iter().map(|w| serde_json::json!({
                        "source": w.source_id,
                        "path": w.path,
                        "message": w.message,
                    })).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
                return Ok(if errors == 0 { OK } else { FAILURE });
            }
            crate::ux::line("");
            crate::ux::line(format!("  {}", ui.title(&t("skills.validate.title"))));
            crate::ux::line("");
            if selected.is_empty() {
                crate::ux::line(format!("  {}", ui.dim(&t("skills.list.empty"))));
                crate::ux::line("");
                return Ok(OK);
            }
            for skill in &selected {
                let badge = if skill.has_errors() {
                    ui.fail(&t("skills.validate.badge_fail"))
                } else if skill.has_warnings() {
                    ui.warn(&t("skills.validate.badge_warn"))
                } else {
                    ui.ok(&t("skills.validate.badge_ok"))
                };
                crate::ux::line(format!(
                    "  {badge}  {} [{}] ({})",
                    skill.name,
                    skill.source.id(),
                    skill.skill_file.display()
                ));
                for issue in &skill.issues {
                    let msg = match issue.severity {
                        skills::Severity::Error => ui.fail(&issue.message),
                        skills::Severity::Warning => ui.warn(&issue.message),
                    };
                    crate::ux::line(format!("      {msg}"));
                }
            }
            for warn in &catalog.source_warnings {
                crate::ux::line(format!("  {}", ui.warn(&warn.message)));
            }
            crate::ux::line("");
            let checked = tn("skills.plural.skills", selected.len() as u64, &[]);
            let err_text = tn("skills.plural.errors", errors as u64, &[]);
            let warn_text = tn("skills.plural.warnings", warnings as u64, &[]);
            crate::ux::line(format!(
                "  {}",
                tr(
                    "skills.validate.summary",
                    &[
                        ("checked", &checked),
                        ("errors", &err_text),
                        ("warnings", &warn_text),
                    ],
                )
            ));
            crate::ux::line("");
            Ok(if errors == 0 { OK } else { FAILURE })
        }
        SkillsCommand::Install { path, enable } => {
            let expanded = paths::expand_tilde(&path)?;
            let outcome =
                skills::install_local(&settings.workspace, &settings.home, &expanded, enable)?;
            crate::ux::line(tr(
                "skills.install.done",
                &[
                    ("ok", &ui.ok(&t("skills.install.ok_label"))),
                    ("name", &outcome.name),
                    ("dest", &outcome.destination.display()),
                ],
            ));
            if outcome.enabled {
                crate::ux::line(format!("  {}", ui.ok(&t("skills.install.enabled_note"))));
            } else {
                crate::ux::line(format!(
                    "  {}",
                    ui.dim(&tr(
                        "skills.install.disabled_note",
                        &[("name", &outcome.name)],
                    ))
                ));
            }
            for warn in &outcome.warnings {
                crate::ux::line(format!("  {}", ui.warn(&warn.message)));
            }
            Ok(OK)
        }
        SkillsCommand::Enable { name, source } => {
            let updated = skills::set_enabled(
                &settings.workspace,
                &settings.home,
                &settings.skills.extra_dirs,
                &name,
                source.as_deref(),
                true,
            )?;
            crate::ux::line(tr(
                "skills.enable.done",
                &[
                    ("ok", &ui.ok(&t("skills.status.enabled"))),
                    ("name", &updated.name),
                    ("source", &updated.source.id()),
                ],
            ));
            if let skills::SkillStatus::ConflictShadowed { by_source } = &updated.status {
                crate::ux::line(format!(
                    "  {}",
                    ui.warn(&tr(
                        "skills.enable.shadowed_warn",
                        &[("name", &updated.name), ("source", by_source)],
                    ))
                ));
            }
            Ok(OK)
        }
        SkillsCommand::Disable { name, source } => {
            let updated = skills::set_enabled(
                &settings.workspace,
                &settings.home,
                &settings.skills.extra_dirs,
                &name,
                source.as_deref(),
                false,
            )?;
            crate::ux::line(tr(
                "skills.disable.done",
                &[
                    ("ok", &ui.ok(&t("skills.status.disabled"))),
                    ("name", &updated.name),
                    ("source", &updated.source.id()),
                ],
            ));
            Ok(OK)
        }
        SkillsCommand::Remove { name, source, yes } => {
            let catalog = skills::discover(
                &settings.workspace,
                &settings.home,
                &settings.skills.extra_dirs,
            )?;
            let target = skills::resolve_single(&catalog, &name, source.as_deref())?;
            if matches!(target.source.kind, skills::SourceKind::Extra(_)) {
                bail!(
                    "{}",
                    tr(
                        "skills.remove.readonly_extra",
                        &[
                            ("name", &target.name),
                            ("path", &target.source.root.display()),
                        ],
                    )
                );
            }
            let target_path = if target.format == skills::SkillFormat::LegacySingleFile {
                target.skill_file.clone()
            } else {
                target.dir_path.clone()
            };
            if !yes {
                let terminal = crate::prompt::Terminal::detect(ui.clone());
                let question = tr(
                    "skills.remove.confirm",
                    &[
                        ("name", &target.name),
                        ("source", &target.source.id()),
                        ("path", &target_path.display()),
                    ],
                );
                if !terminal.confirm(&question, false)? {
                    crate::ux::line(format!("  {}", ui.dim(&t("skills.remove.cancelled"))));
                    return Ok(OK);
                }
            }
            let removed = skills::remove_skill(
                &settings.workspace,
                &settings.home,
                &settings.skills.extra_dirs,
                &name,
                Some(&target.source.id()),
            )?;
            crate::ux::line(tr(
                "skills.remove.done",
                &[
                    ("ok", &ui.ok(&t("skills.remove.ok_label"))),
                    ("name", &removed.name),
                    ("source", &removed.source.id()),
                ],
            ));
            Ok(OK)
        }
        SkillsCommand::Migrate { name, apply } => {
            let plans = skills::plan_migrations(
                &settings.workspace,
                &settings.home,
                &settings.skills.extra_dirs,
                name.as_deref(),
            )?;
            if plans.is_empty() {
                crate::ux::line(format!("  {}", ui.dim(&t("skills.migrate.none"))));
                return Ok(OK);
            }
            if !apply {
                crate::ux::line("");
                crate::ux::line(format!(
                    "  {}",
                    ui.title(&t("skills.migrate.preview_title"))
                ));
                crate::ux::line("");
                for plan in &plans {
                    crate::ux::line(format!(
                        "  {} -> {}",
                        plan.source_path.display(),
                        plan.target_path.display()
                    ));
                    crate::ux::line(format!(
                        "    {}",
                        ui.dim(&tr(
                            "skills.migrate.backup_line",
                            &[("path", &plan.backup_path.display())],
                        ))
                    ));
                }
                crate::ux::line("");
                crate::ux::line(format!("  {}", ui.dim(&t("skills.migrate.apply_hint"))));
                crate::ux::line("");
                return Ok(OK);
            }
            let applied = skills::apply_migrations(
                &settings.workspace,
                &settings.home,
                &settings.skills.extra_dirs,
                name.as_deref(),
            )?;
            for plan in &applied {
                crate::ux::line(tr(
                    "skills.migrate.applied",
                    &[
                        ("ok", &ui.ok(&t("skills.migrate.ok_label"))),
                        ("name", &plan.new_name),
                        ("dest", &plan.target_path.display()),
                        ("backup", &plan.backup_path.display()),
                    ],
                ));
            }
            Ok(OK)
        }
    }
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
        "compact",
        "models",
        "model",
        "effort",
        "task",
        "quarantine",
        "skills",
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
        assert!(matches!(
            parse_args(&["compact", "demo", "--status"]).unwrap(),
            Command::Compact { session: Some(s), status: true, json: false } if s == "demo"
        ));
        assert!(matches!(
            parse_args(&["models", "--refresh", "--provider", "deepseek", "--json"]).unwrap(),
            Command::Models {
                provider: Some(p),
                refresh: true,
                all: false,
                json: true
            } if p == "deepseek"
        ));
        assert!(matches!(
            parse_args(&["task", "cancel", "demo"]).unwrap(),
            Command::Task { action, session: Some(s), json: false } if action == "cancel" && s == "demo"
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
            Some("compact"),
            Some("models"),
            Some("model"),
            Some("effort"),
            Some("task"),
            Some("quarantine"),
            Some("skills"),
        ] {
            let text = help_text(topic);
            assert!(!text.is_empty(), "{topic:?}");
            assert!(!text.contains("no help"), "{topic:?}");
        }
    }
}
