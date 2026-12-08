use anyhow::{Context, Result, bail};
use nico_agents::{
    agent, auth, config,
    ilink::{self, Endpoint},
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
        "chat" => {}
        _ => bail!(
            "Usage: nico-agents <chat|serve|auth|quarantine>\n  chat <session> [message]\n  serve\n  auth <deepseek|ilink|openai>\n  quarantine <list|show|discard|retry> [name] [--force-unsafe]"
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
