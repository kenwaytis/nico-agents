use anyhow::{Context, Result, bail};
use nico_agents::{
    agent, auth, config, dream,
    ilink::{self, Endpoint},
    runtime::{Activity, format_utc, now_ms},
    workspace,
};
use std::io::{self, Read};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    match command.as_str() {
        "auth" => match args.next().as_deref() {
            Some("deepseek") => return auth::set_deepseek(),
            Some("ilink") => return ilink::login().await,
            Some("openai") => return nico_agents::openai::login().await,
            _ => bail!("Usage: nico-agents auth <deepseek|ilink|openai>"),
        },
        "serve" => return serve().await,
        "quarantine" => return quarantine(args.next(), args.next()).await,
        "dream" => return dream_command(args.collect()).await,
        "workspace" => return workspace_command(args.collect()),
        "chat" => {}
        _ => bail!(
            "Usage: nico-agents <chat|serve|auth|quarantine|dream|workspace>\n  chat <session> [message]\n  serve\n  dream [--force]\n  workspace [init|status]\n  auth <deepseek|ilink|openai>\n  quarantine <list|show|discard|retry> [name] [--force-unsafe]"
        ),
    }
    let id = args.next().context("missing session name")?;
    let message = match args.next() {
        Some(s) => s,
        None => {
            let mut s = String::new();
            io::stdin().take(32769).read_to_string(&mut s)?;
            s
        }
    };
    let settings = agent::Settings::from_config(&config::Config::load()?);
    let answer = agent::run_turn(&settings, &id, &message, true).await?;
    if !answer.is_empty() {
        println!();
    }
    Ok(())
}

async fn serve() -> Result<()> {
    let settings = agent::Settings::from_config(&config::Config::load()?);
    let (ep, _lock) = Endpoint::from_private_store()?;
    ilink::serve(ep, settings).await
}

/// Runs one Dreaming run in the foreground.
async fn dream_command(args: Vec<String>) -> Result<()> {
    let force = args.iter().any(|arg| arg == "--force");
    if args.iter().any(|arg| arg != "--force") {
        bail!("Usage: nico-agents dream [--force]");
    }
    let settings = agent::Settings::from_config(&config::Config::load()?);
    agent::prepare(&settings)?;
    let activity = Activity::new();
    let report =
        dream::run_once(&settings, &activity, dream::Trigger::Manual { force }, true).await?;
    match report.status {
        dream::Status::Completed => {
            println!(
                "\nDreaming {} completed: {} records from {} conversation(s); {} model calls, {} tool calls.",
                report.run_id, report.turns, report.sessions, report.model_calls, report.tool_calls
            );
            Ok(())
        }
        dream::Status::Skipped => {
            println!("Dreaming skipped: {}", report.reason);
            Ok(())
        }
        dream::Status::Cancelled => bail!("Dreaming was cancelled: {}", report.reason),
        dream::Status::Failed => bail!("Dreaming failed: {}", report.reason),
    }
}

fn workspace_command(args: Vec<String>) -> Result<()> {
    let settings = agent::Settings::from_config(&config::Config::load()?);
    match args.first().map(String::as_str) {
        Some("init") => {
            let created = agent::prepare(&settings)?;
            if created.created.is_empty() {
                out("Workspace already initialized; nothing created.");
            } else {
                out(format!("Created: {}", created.created.join(", ")));
            }
            workspace_status(&settings)
        }
        None | Some("status") => {
            agent::prepare(&settings)?;
            workspace_status(&settings)
        }
        Some(other) => {
            bail!("unknown workspace command `{other}`; usage: nico-agents workspace [init|status]")
        }
    }
}

/// Writes one line, ignoring a closed stdout (for example `... | head`).
fn out(line: impl std::fmt::Display) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stdout(), "{line}");
}

fn workspace_status(settings: &agent::Settings) -> Result<()> {
    out(format!("workspace   {}", settings.workspace.display()));
    out(format!("sessions    {}", settings.sessions.display()));
    out(format!("state       {}", settings.home.display()));
    for mode in [agent::Mode::Awake, agent::Mode::Dreaming] {
        let context = workspace::build_system_prompt(&settings.workspace, mode, &settings.context)?;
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
    let records = nico_agents::session::list(&settings.sessions)?;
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
            format_utc(checkpoint.last_success_ms)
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
            format_utc(dream::next_due_ms(
                &checkpoint,
                settings.dream.interval_secs,
            ))
        }
    ));
    out(format!(
        "  positions    {} (now {})",
        checkpoint.positions.len(),
        format_utc(now_ms())
    ));
    out(format!(
        "sessions     {} record(s), {bytes} bytes",
        records.len()
    ));
    Ok(())
}

async fn quarantine(action: Option<String>, name: Option<String>) -> Result<()> {
    let force = name.as_deref() == Some("--force-unsafe")
        || std::env::args().any(|arg| arg == "--force-unsafe");
    let name = name.filter(|n| n != "--force-unsafe");
    match action.as_deref() {
        Some("list") => ilink::quarantine_list(),
        Some("show") => ilink::quarantine_show(name.as_deref().context("missing quarantine name")?),
        Some("discard") => {
            ilink::quarantine_discard(name.as_deref().context("missing quarantine name")?)
        }
        Some("retry") => {
            ilink::quarantine_retry(name.as_deref().context("missing quarantine name")?, force)
        }
        _ => {
            bail!("Usage: nico-agents quarantine <list|show|discard|retry> [name] [--force-unsafe]")
        }
    }
}
