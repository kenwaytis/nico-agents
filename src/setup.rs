//! `nico setup`: the orchestration layer for the first configuration.
//!
//! Setup owns no data and no protocol. It asks questions, then calls the parts
//! that already exist: `workspace` for directories, `auth`/`openai`/`ilink` for
//! credentials, `configure` for the file, `service` for systemd and `status`
//! for the final board. Every step is written to the configuration as soon as
//! it succeeds, so Ctrl-C in the middle leaves a consistent, resumable state
//! instead of a half-configured one.
//!
//! Two rules shape the presentation: a value is only shown as true when it was
//! actually verified (a model answered, WeChat authorized, systemd reports the
//! unit active), and no step silently replaces credentials, an owner binding or
//! a workspace that already exists.

use crate::{
    agent::{self, Settings},
    art::{self, Mood},
    auth, configure, dream, ilink, model, openai, paths,
    prompt::{Choice, Terminal},
    service::{self, Availability, Installation},
    status,
    ux::{Spinner, Ui},
};
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub const TAGLINE: &str = "A little agent with a long memory.";

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// `--workspace PATH`
    pub workspace: Option<String>,
    /// `--provider deepseek|openai`
    pub provider: Option<String>,
    /// `--model NAME`
    pub model: Option<String>,
    /// `--terminal-only`
    pub terminal_only: bool,
    /// `--no-service`
    pub no_service: bool,
    /// `--no-dream`
    pub no_dream: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    WeChat,
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServicePlan {
    Install,
    ConfigureOnly,
    Foreground,
}

impl ServicePlan {
    fn label(self) -> &'static str {
        match self {
            Self::Install => "Installed and started",
            Self::ConfigureOnly => "Not started (configured only)",
            Self::Foreground => "Foreground (`nico serve`)",
        }
    }
}

/// What the wizard has decided so far.
struct Plan {
    workspace: PathBuf,
    home: PathBuf,
    provider: String,
    model: String,
    authenticated: bool,
    channel: Channel,
    owner_bound: bool,
    /// A different WeChat account replaced the previous owner during this run.
    owner_changed: bool,
    dream_enabled: bool,
    dream_model: Option<(String, String)>,
    service: ServicePlan,
    service_running: bool,
    /// A service was already active when setup started.
    service_was_active: bool,
    /// The running process still uses the previous configuration.
    restart_required: bool,
    linger_note: Option<String>,
}

pub async fn run(ui: Ui, options: Options) -> Result<i32> {
    let terminal = Terminal::detect(ui.clone());
    let config = crate::config::Config::load()?;
    welcome(&terminal, &ui);

    if !terminal.is_interactive() {
        return non_interactive(&ui, &config);
    }

    if !config.allow_write {
        terminal.blank();
        terminal.say(format!(
            "  {}",
            ui.warn(
                "This configuration has legacy `allow_write = false` from v0.3.x. \
                 In v0.4.0, Nico introduces a general-purpose `bash` tool that runs with \
                 the deploying OS account's privileges, so `allow_write = false` can no \
                 longer enforce read-only operation."
            )
        ));
        if !terminal.confirm(
            "Adopt the v0.4.0 OS-account permission model and enable tools?",
            false,
        )? {
            bail!(
                "setup cancelled: legacy `allow_write = false` was kept. \
                 Stay on v0.3.1 if you require a read-only document agent."
            );
        }
        configure::set("allow_write", "true")?;
    }

    let plan = initial_plan(&config, &options)?;
    let mut setup = Setup {
        ui,
        terminal,
        config,
        plan,
        wrote_config: false,
    };

    // Step 1 — workspace
    setup.step_workspace(&options)?;
    // Step 2 — model and authentication
    setup.step_model(&options).await?;
    // Step 3 — channel and owner
    setup.step_channel(&options).await?;
    // Step 4 — memory and dreaming
    setup.step_dream(&options)?;
    // Step 5 — background service
    setup.step_service(&options).await?;
    // Step 6 — review
    setup.finish().await
}

struct Setup {
    ui: Ui,
    terminal: Terminal,
    config: crate::config::Config,
    plan: Plan,
    wrote_config: bool,
}

fn welcome(terminal: &Terminal, ui: &Ui) {
    if art::print(ui, Mood::Awake, true) {
        terminal.say("");
    }
    terminal.say("");
    terminal.say(format!(
        "  {} {}",
        ui.title("Welcome to Nico"),
        ui.dim(&format!("v{}", env!("CARGO_PKG_VERSION")))
    ));
    terminal.say(format!("  {}", ui.brand(TAGLINE)));
    terminal.say("");
    terminal.say(format!("  {}", ui.dim("Let's get to know each other.")));
    terminal.say(format!(
        "  {}",
        ui.dim("Ctrl-C at any point keeps what is already configured.")
    ));
    if service::is_root() {
        terminal.say("");
        terminal.say(format!(
            "  {}",
            ui.warn(
                "Running as root: Nico's bash tool executes commands with root privileges. \
                 Use a dedicated non-root account if you want OS-level isolation."
            )
        ));
    }
}

fn initial_plan(config: &crate::config::Config, options: &Options) -> Result<Plan> {
    let workspace = match &options.workspace {
        Some(value) => paths::expand(value)?,
        None => match configure::configured("workspace") {
            Some(_) => config.workspace.clone(),
            None => paths::default_workspace()?,
        },
    };
    let home = match configure::configured("home") {
        Some(_) => config.home.clone(),
        None => paths::default_state_dir()?,
    };
    let provider = options
        .provider
        .clone()
        .unwrap_or_else(|| config.provider.clone());
    let model = options.model.clone().unwrap_or_else(|| {
        if provider == config.provider {
            config.model.clone()
        } else {
            default_model(&provider)
        }
    });
    Ok(Plan {
        workspace,
        home,
        provider,
        model,
        authenticated: false,
        channel: if options.terminal_only {
            Channel::Terminal
        } else {
            Channel::WeChat
        },
        owner_bound: false,
        owner_changed: false,
        dream_enabled: !options.no_dream && config.dream.enabled,
        dream_model: config
            .dream
            .provider
            .clone()
            .zip(config.dream.model.clone()),
        service: ServicePlan::Foreground,
        service_running: false,
        service_was_active: false,
        restart_required: false,
        linger_note: None,
    })
}

pub fn default_model(provider: &str) -> String {
    match provider {
        "deepseek" => "deepseek-chat".to_owned(),
        // The ChatGPT subscription model list is account specific; setup asks
        // instead of guessing, and this default only keeps the prompt useful.
        _ => String::new(),
    }
}

/// A non-interactive run reports what exists and what is missing, then stops.
///
/// It never prompts and never waits: that is the whole point on a server, in a
/// cron job or under `curl | bash`.
fn non_interactive(ui: &Ui, config: &crate::config::Config) -> Result<i32> {
    let snapshot = status::collect()?;
    crate::ux::line("");
    crate::ux::line(format!("  {}", ui.title("Nico setup")));
    crate::ux::line("");
    crate::ux::line(format!(
        "  {}",
        ui.dim("stdin/stdout is not a terminal, so nothing can be asked.")
    ));
    crate::ux::line("");
    if !config.allow_write {
        crate::ux::line(ui.row(
            "Permissions",
            &ui.fail("blocked (legacy allow_write = false; confirm v0.4.0 OS-account model)"),
            18,
        ));
    }
    let checks = [
        ("Workspace", snapshot.workspace_ready),
        ("Model credentials", !snapshot.credentials.is_missing()),
        (
            "WeChat owner",
            !matches!(snapshot.owner, status::OwnerView::NotBound),
        ),
        ("Service", snapshot.service == status::ServiceView::Running),
    ];
    for (name, done) in checks {
        let mark = if done {
            ui.ok("ready")
        } else {
            ui.warn("missing")
        };
        crate::ux::line(ui.row(name, &mark, 18));
    }
    crate::ux::line("");
    if config.allow_write && snapshot.service == status::ServiceView::Running {
        crate::ux::line(format!(
            "  {}",
            ui.ok("Nico is already running; nothing to do.")
        ));
        return Ok(0);
    }
    crate::ux::line(format!(
        "  {}",
        ui.warn("Setup needs a terminal for model keys and the WeChat QR code.")
    ));
    crate::ux::line("");
    crate::ux::line("  Run this on a TTY, for example over SSH:");
    crate::ux::line(format!("    {}", ui.bold("nico setup")));
    crate::ux::line("  Or configure the parts separately:");
    crate::ux::line(format!("    {}", ui.bold("nico auth deepseek")));
    crate::ux::line(format!("    {}", ui.bold("nico auth ilink")));
    crate::ux::line(format!("    {}", ui.bold("nico service install")));
    crate::ux::line("");
    Ok(3)
}

impl Setup {
    fn settings(&self) -> Settings {
        let mut settings = Settings::from_config(&self.config);
        settings.workspace = self.plan.workspace.clone();
        settings.home = self.plan.home.clone();
        if configure::configured("sessions").is_none() {
            settings.sessions = settings.workspace.join("sessions");
        }
        settings.provider = self.plan.provider.clone();
        settings.model = self.plan.model.clone();
        settings
    }

    fn write(&mut self, values: &[(String, String)]) -> Result<()> {
        configure::apply(values)?;
        self.wrote_config = true;
        self.config = crate::config::Config::load()?;
        Ok(())
    }

    // --- step 1 -----------------------------------------------------------
    fn step_workspace(&mut self, options: &Options) -> Result<()> {
        self.terminal.blank();
        self.terminal.say(self.ui.title("Workspace"));
        self.terminal.say(format!(
            "  {}",
            self.ui.dim(
                "Everything Nico remembers lives in documents in one directory: \
                 identity, memory, knowledge, skills and the raw conversation log."
            )
        ));
        let current = self.plan.workspace.clone();
        let mut chosen = current.clone();
        if options.workspace.is_none() {
            let default = current.display().to_string();
            let index = self.terminal.select(
                "Where should Nico live?",
                &[
                    Choice::new("Keep this directory").hint(&default),
                    Choice::new("Choose another directory"),
                ],
                0,
            )?;
            if index == 1 {
                let value = self.terminal.text("Workspace directory", Some(&default))?;
                chosen = paths::expand(&value)?;
            }
        }
        if !chosen.is_absolute() {
            bail!(
                "workspace must be an absolute path (got {})",
                chosen.display()
            );
        }
        self.plan.workspace = chosen;

        // Create the skeleton through the existing workspace logic, which never
        // overwrites an existing document.
        let settings = self.settings();
        writable_check(&settings.workspace)?;
        let created = agent::prepare(&settings)?;
        if created.created.is_empty() {
            self.terminal.say(format!(
                "  {}",
                self.ui.dim("Existing workspace, nothing overwritten.")
            ));
        } else {
            self.terminal
                .say(format!("  {}", self.ui.ok("Workspace ready")));
            self.terminal.say(format!(
                "  {}",
                self.ui
                    .dim(&format!("created: {}", created.created.join(", ")))
            ));
        }
        self.write(&[
            (
                "workspace".to_owned(),
                self.plan.workspace.display().to_string(),
            ),
            ("home".to_owned(), self.plan.home.display().to_string()),
        ])?;
        Ok(())
    }

    // --- step 2 -----------------------------------------------------------
    async fn step_model(&mut self, options: &Options) -> Result<()> {
        self.terminal.blank();
        self.terminal.say(self.ui.title("Model"));
        let previous = self.config.provider.clone();
        if options.provider.is_none() {
            let choices = [
                Choice::new("DeepSeek — API key").hint("deepseek-chat and friends"),
                Choice::new("OpenAI — ChatGPT subscription").hint("OAuth device login"),
            ];
            let default = if self.plan.provider == "openai" { 1 } else { 0 };
            let index = self
                .terminal
                .select("Choose your model provider", &choices, default)?;
            self.plan.provider = if index == 0 { "deepseek" } else { "openai" }.to_owned();
            if self.plan.provider != previous && options.model.is_none() {
                self.plan.model = default_model(&self.plan.provider);
            }
        }

        // Credentials, never replacing a working one by default.
        match self.plan.provider.as_str() {
            "deepseek" => self.deepseek_credentials()?,
            "openai" => self.openai_credentials().await?,
            other => bail!("unsupported provider {other}"),
        }

        if self.plan.model.trim().is_empty() || options.model.is_none() {
            let default = if self.plan.model.trim().is_empty() {
                None
            } else {
                Some(self.plan.model.clone())
            };
            let prompt = if self.plan.provider == "openai" {
                "Model name available to your ChatGPT account"
            } else {
                "Model name"
            };
            self.plan.model = self.terminal.text(prompt, default.as_deref())?;
        }

        self.write(&[
            ("provider".to_owned(), self.plan.provider.clone()),
            ("model".to_owned(), self.plan.model.clone()),
        ])?;

        // A real, minimal request: authentication and the model name are only
        // reported as working once something actually answered. Consent is asked
        // once; retries after a failure do not ask again.
        let verify = self.terminal.confirm(
            "Send one tiny request now to check the credentials? (uses a little quota)",
            true,
        )?;
        if !verify {
            self.terminal.say(format!(
                "  {}",
                self.ui
                    .warn("Skipped: credentials are stored but unverified.")
            ));
            self.plan.authenticated = false;
            return Ok(());
        }
        loop {
            let settings = self.settings();
            let spinner = Spinner::start(&self.ui, "asking the model");
            let outcome = verify_model(&settings).await;
            spinner.stop();
            match outcome {
                Ok(elapsed) => {
                    self.plan.authenticated = true;
                    self.terminal.say(format!(
                        "  {}",
                        self.ui.ok(&format!(
                            "{} answered in {:.1} s",
                            self.plan.model,
                            elapsed.as_secs_f32()
                        ))
                    ));
                    return Ok(());
                }
                Err(error) => {
                    self.terminal
                        .say(format!("  {}", self.ui.fail(&one_line(&error))));
                    let choice = self.terminal.select(
                        "What now?",
                        &[
                            Choice::new("Try again"),
                            Choice::new("Enter the credentials again"),
                            Choice::new("Keep the configuration unverified"),
                            Choice::new("Stop here (configuration is kept)"),
                        ],
                        0,
                    )?;
                    match choice {
                        0 => continue,
                        1 => {
                            match self.plan.provider.as_str() {
                                "deepseek" => self.reenter_deepseek()?,
                                _ => self.openai_credentials().await?,
                            }
                            continue;
                        }
                        2 => {
                            self.plan.authenticated = false;
                            return Ok(());
                        }
                        _ => {
                            bail!(
                                "setup stopped before verification; run `nico setup` again when the credentials work"
                            );
                        }
                    }
                }
            }
        }
    }

    fn deepseek_credentials(&mut self) -> Result<()> {
        if auth::deepseek_present() {
            let index = self.terminal.select(
                "A DeepSeek key is already stored",
                &[
                    Choice::new("Keep the stored key"),
                    Choice::new("Enter a new key"),
                ],
                0,
            )?;
            if index == 0 {
                return Ok(());
            }
        }
        self.reenter_deepseek()
    }

    fn reenter_deepseek(&mut self) -> Result<()> {
        let key = self
            .terminal
            .secret("Paste your DeepSeek API key (it is not echoed)")?;
        auth::save_deepseek(&key)?;
        self.terminal.say(format!(
            "  {}",
            self.ui
                .ok("DeepSeek key stored in the private credential directory")
        ));
        Ok(())
    }

    async fn openai_credentials(&mut self) -> Result<()> {
        if auth::openai_present() {
            let index = self.terminal.select(
                "An OpenAI ChatGPT login is already stored",
                &[
                    Choice::new("Keep the stored login"),
                    Choice::new("Sign in again"),
                ],
                0,
            )?;
            if index == 0 {
                return Ok(());
            }
        }
        self.terminal.say(format!(
            "  {}",
            self.ui.dim(
                "No browser is needed: open the address below on any device and enter the code."
            )
        ));
        openai::login()
            .await
            .context("OpenAI login did not complete")?;
        self.terminal.say(format!(
            "  {}",
            self.ui.ok("OpenAI subscription authorized")
        ));
        Ok(())
    }

    // --- step 3 -----------------------------------------------------------
    async fn step_channel(&mut self, options: &Options) -> Result<()> {
        self.terminal.blank();
        self.terminal.say(self.ui.title("Channel"));
        if options.terminal_only {
            self.plan.channel = Channel::Terminal;
        } else {
            let index = self.terminal.select(
                "How shall we talk?",
                &[
                    Choice::new("WeChat (iLink)").hint("scan a QR code once; owner only"),
                    Choice::new("Terminal only").hint("`nico chat`, no channels"),
                ],
                0,
            )?;
            self.plan.channel = if index == 0 {
                Channel::WeChat
            } else {
                Channel::Terminal
            };
        }
        if self.plan.channel == Channel::Terminal {
            self.terminal.say(format!(
                "  {}",
                self.ui
                    .dim("Terminal only: start `nico serve` only if you want a channel later.")
            ));
            return Ok(());
        }
        loop {
            let keep = auth::ilink_present()
                && self.terminal.select(
                    "A WeChat account is already bound to Nico",
                    &[
                        Choice::new("Keep the bound account"),
                        Choice::new("Scan a new QR code"),
                    ],
                    0,
                )? == 0;
            if keep {
                self.plan.owner_bound = true;
                self.terminal.say(format!(
                    "  {}",
                    self.ui.ok("Existing WeChat authorization kept")
                ));
                break;
            }
            self.terminal.say(format!(
                "  {}",
                self.ui
                    .dim("Scan this QR code with the WeChat account that should own Nico.")
            ));
            // The scanning account becomes the owner. Replacing an existing owner
            // is a change to a security boundary, so it is announced rather than
            // silently applied.
            let previous_owner = auth::ilink_owner();
            match ilink::login().await {
                Ok(()) => {
                    let bound = auth::ilink_present();
                    if bound {
                        self.plan.owner_bound = true;
                        let new_owner = auth::ilink_owner();
                        self.plan.owner_changed = matches!(
                            (&previous_owner, &new_owner),
                            (Some(old), Some(new)) if old != new
                        );
                        self.terminal.say(format!(
                            "  {}",
                            self.ui.ok("WeChat authorized and owner bound")
                        ));
                        if self.plan.owner_changed {
                            self.terminal.say(format!(
                                "  {}",
                                self.ui.warn(
                                    "This is a different WeChat account: it is now the only one who can talk to Nico."
                                )
                            ));
                        }
                    } else {
                        self.terminal.say(format!(
                            "  {}",
                            self.ui
                                .fail("WeChat login did not produce an owner binding")
                        ));
                    }
                    break;
                }
                Err(error) => {
                    self.terminal
                        .say(format!("  {}", self.ui.fail(&one_line(&error))));
                    let choice = self.terminal.select(
                        "What now?",
                        &[
                            Choice::new("Show a new QR code"),
                            Choice::new("Terminal only for now"),
                            Choice::new("Stop here (configuration is kept)"),
                        ],
                        0,
                    )?;
                    match choice {
                        0 => continue,
                        1 => {
                            self.plan.channel = Channel::Terminal;
                            break;
                        }
                        _ => bail!(
                            "setup stopped during channel setup; run `nico setup` again when ready"
                        ),
                    }
                }
            }
        }
        Ok(())
    }

    // --- step 4 -----------------------------------------------------------
    fn step_dream(&mut self, options: &Options) -> Result<()> {
        self.terminal.blank();
        self.terminal.say(self.ui.title("Memory and dreaming"));
        self.terminal.say(format!(
            "  {}",
            self.ui.dim("Nico can organize memories while you're away.")
        ));
        self.terminal.say(format!(
            "  {}",
            self.ui
                .dim("Dreaming uses your configured model and may consume model quota.")
        ));
        let enabled = if options.no_dream {
            false
        } else {
            self.terminal
                .confirm("May Nico dream?", self.config.dream.enabled)?
        };
        self.plan.dream_enabled = enabled;
        let mut values = vec![("dream.enabled".to_owned(), enabled.to_string())];
        let mut clear_overrides = true;
        if enabled {
            let inherit = self.terminal.confirm(
                "Use the same model as conversation?",
                self.plan.dream_model.is_none(),
            )?;
            if !inherit {
                clear_overrides = false;
                let choices = [
                    Choice::new("DeepSeek — API key"),
                    Choice::new("OpenAI — ChatGPT subscription"),
                ];
                let default = if self.plan.provider == "openai" { 1 } else { 0 };
                let index =
                    self.terminal
                        .select("Which provider should dream?", &choices, default)?;
                let provider = if index == 0 { "deepseek" } else { "openai" }.to_owned();
                let model = self.terminal.text(
                    "Dreaming model name",
                    Some(&if provider == self.plan.provider {
                        self.plan.model.clone()
                    } else {
                        default_model(&provider)
                    }),
                )?;
                self.plan.dream_model = Some((provider.clone(), model.clone()));
                values.push(("dream.provider".to_owned(), provider));
                values.push(("dream.model".to_owned(), model));
            } else {
                self.plan.dream_model = None;
            }
        } else {
            self.plan.dream_model = None;
        }
        self.write(&values)?;
        // "Inherit" means the override keys must be absent, not empty.
        if clear_overrides {
            configure::unset("dream.provider")?;
            configure::unset("dream.model")?;
            self.config = crate::config::Config::load()?;
        }
        self.terminal.say(format!(
            "  {}",
            self.ui.ok(if enabled {
                "Dreaming enabled"
            } else {
                "Dreaming disabled"
            })
        ));
        Ok(())
    }

    // --- step 5 -----------------------------------------------------------
    async fn step_service(&mut self, options: &Options) -> Result<()> {
        self.terminal.blank();
        self.terminal.say(self.ui.title("Background service"));
        let availability = service::availability();
        if let Availability::Unsupported(reason) = &availability {
            self.terminal.say(format!("  {}", self.ui.warn(reason)));
            self.plan.service = ServicePlan::Foreground;
            self.terminal.say(format!(
                "  {}",
                self.ui
                    .dim("You can start Nico in the foreground with `nico serve`.")
            ));
            return Ok(());
        }
        self.terminal.say(format!(
            "  {}",
            self.ui.dim(
                "A background service keeps Nico awake after you close SSH, and can start at boot."
            )
        ));
        // A service that is already running keeps the *old* configuration in
        // memory: `systemctl start` on an active unit is a no-op, so this has to
        // be decided before the plan is carried out.
        self.plan.service_was_active = service::status()
            .ok()
            .flatten()
            .is_some_and(|status| status.is_active());
        if self.plan.service_was_active && self.wrote_config {
            self.terminal.say(format!(
                "  {}",
                self.ui
                    .warn("A service is already running with the previous configuration.")
            ));
        }
        let choice = if options.no_service {
            1
        } else {
            self.terminal.select(
                "Shall Nico stay awake in the background?",
                &[
                    Choice::new(if self.plan.service_was_active {
                        "Keep it running (restart with the new configuration)"
                    } else {
                        "Install and start now"
                    })
                    .hint("systemd service"),
                    Choice::new("Configure only, start later"),
                    Choice::new("Foreground only"),
                ],
                0,
            )?
        };
        self.plan.service = match choice {
            0 => ServicePlan::Install,
            1 => ServicePlan::ConfigureOnly,
            _ => ServicePlan::Foreground,
        };
        if self.plan.service != ServicePlan::Install {
            self.terminal.say(format!(
                "  {}",
                self.ui.dim(match self.plan.service {
                    ServicePlan::ConfigureOnly =>
                        "Start it later with `nico service install && nico start`.",
                    _ => "Start it with `nico serve` when you want it.",
                })
            ));
            // Leaving a running process on the previous configuration is allowed,
            // but it must not be reported as if the new one were live.
            if self.plan.service_was_active && self.wrote_config {
                self.plan.restart_required = true;
                self.terminal.say(format!(
                    "  {}",
                    self.ui.warn(
                        "The running process still uses the old configuration; `nico restart` applies it."
                    )
                ));
            }
            return Ok(());
        }

        let binary = std::env::current_exe().context("cannot locate the running binary")?;
        let installation = Installation::detect(binary.canonicalize().unwrap_or(binary))?;
        let spinner = Spinner::start(&self.ui, "installing the service");
        let result = install_and_start(&installation, self.plan.service_was_active);
        spinner.stop();
        match result {
            Ok(status) => {
                self.plan.service_running = status.is_active();
                self.terminal.say(format!(
                    "  {}",
                    self.ui.ok(&format!(
                        "Service installed and {}",
                        if self.plan.service_running {
                            "running"
                        } else {
                            "starting"
                        }
                    ))
                ));
            }
            Err(error) => {
                self.terminal
                    .say(format!("  {}", self.ui.fail(&one_line(&error))));
                self.plan.service = ServicePlan::ConfigureOnly;
                self.plan.service_running = false;
                self.terminal.say(format!(
                    "  {}",
                    self.ui
                        .dim("Configuration is kept. Diagnose with `nico doctor` and `nico logs`.")
                ));
                return Ok(());
            }
        }

        // Lingering decides whether the service survives logout on a server.
        if !service::is_root() {
            match service::linger_enabled() {
                Ok(Some(true)) => {}
                Ok(Some(false)) => {
                    self.terminal.say(format!(
                        "  {}",
                        self.ui.warn(
                            "Lingering is off: the service stops when your last session ends."
                        )
                    ));
                    if self.terminal.confirm(
                    "Enable lingering for this user so Nico starts at boot? (`loginctl enable-linger`)",
                    true,
                )? {
                    match service::enable_linger() {
                        Ok(()) => {
                            self.terminal
                                .say(format!("  {}", self.ui.ok("Lingering enabled")));
                            self.plan.linger_note = Some("linger enabled".to_owned());
                        }
                        Err(error) => {
                            self.terminal
                                .say(format!("  {}", self.ui.warn(&one_line(&error))));
                            self.plan.linger_note = Some(
                                "run `loginctl enable-linger $USER` to start at boot".to_owned(),
                            );
                        }
                    }
                } else {
                    self.plan.linger_note = Some(
                        "run `loginctl enable-linger $USER` to start at boot".to_owned(),
                    );
                }
                }
                Ok(None) => {
                    self.plan.linger_note = Some("lingering state unknown".to_owned());
                }
                Err(error) => {
                    self.plan.linger_note = Some(one_line(&error));
                }
            }
        }
        Ok(())
    }

    // --- step 6 -----------------------------------------------------------
    async fn finish(self) -> Result<i32> {
        self.terminal.blank();
        let column = 15;
        art::print(
            &self.ui,
            if self.plan.service_running {
                Mood::Ready
            } else {
                Mood::Sleeping
            },
            false,
        );
        self.terminal.blank();
        self.terminal
            .say(format!("  {}", self.ui.title("Nico setup complete")));
        self.terminal.say("");
        self.terminal.say(self.ui.row(
            "Workspace",
            &self.plan.workspace.display().to_string(),
            column,
        ));
        self.terminal.say(self.ui.row(
            "Provider",
            status::provider_name(&self.plan.provider),
            column,
        ));
        self.terminal
            .say(self.ui.row("Model", &self.plan.model, column));
        self.terminal.say(self.ui.row(
            "Credentials",
            if self.plan.authenticated {
                "Verified"
            } else {
                "Stored, unverified"
            },
            column,
        ));
        self.terminal.say(self.ui.row(
            "WeChat",
            match (self.plan.channel, self.plan.owner_bound) {
                (Channel::Terminal, _) => "Terminal only",
                (Channel::WeChat, true) => "Authorized · owner bound",
                (Channel::WeChat, false) => "Not configured",
            },
            column,
        ));
        let dreaming = if !self.plan.dream_enabled {
            "Disabled".to_owned()
        } else if let Some((provider, model)) = &self.plan.dream_model {
            format!("Enabled · {} / {model}", status::provider_name(provider))
        } else {
            "Enabled · same model".to_owned()
        };
        self.terminal
            .say(self.ui.row("Dreaming", &dreaming, column));
        let service_label = if self.plan.restart_required {
            "Running · restart required".to_owned()
        } else {
            self.plan.service.label().to_owned()
        };
        self.terminal
            .say(self.ui.row("Service", &service_label, column));
        if self.plan.owner_changed {
            self.terminal.say(self.ui.row(
                "Owner",
                "Changed to the account that just scanned",
                column,
            ));
        }
        if let Some(note) = &self.plan.linger_note {
            self.terminal.say(self.ui.row("Boot", note, column));
        }
        self.terminal.say(self.ui.row(
            "Config",
            &paths::config_file()?.display().to_string(),
            column,
        ));
        self.terminal.blank();
        if self.plan.service_running {
            self.terminal.say(format!(
                "  {}",
                self.ui.bold(&self.ui.brand("Nico is awake."))
            ));
        } else {
            self.terminal.say(format!(
                "  {}",
                self.ui.warn("Nico is configured, but not running yet.")
            ));
        }
        self.terminal.blank();
        if self.plan.channel == Channel::WeChat
            && self.plan.owner_bound
            && self.plan.service_running
        {
            self.terminal.say(format!(
                "  {}",
                self.ui
                    .dim("Send a message from the owner's WeChat to say hello.")
            ));
        }
        self.terminal.say(format!(
            "  {}",
            self.ui
                .dim("Next: `nico status`, `nico chat`, `nico logs`, `nico doctor`.")
        ));
        self.terminal.blank();
        self.terminal
            .say(format!("  {}", self.ui.brand("See you on the other side.")));
        Ok(0)
    }
}

fn install_and_start(
    installation: &Installation,
    was_active: bool,
) -> Result<service::ServiceStatus> {
    // `systemctl start` on an active unit does nothing, so an already running
    // service is restarted to pick up the configuration written by this run.
    service::install(
        installation,
        if was_active {
            service::StartMode::Restart
        } else {
            service::StartMode::Start
        },
    )?;
    match service::status()? {
        Some(status) if status.is_active() => Ok(status),
        Some(status) => bail!(
            "the service did not stay active (state: {}/{})",
            status.active_state,
            status.sub_state
        ),
        None => bail!("systemd did not report the unit"),
    }
}

/// Confirms the directory can be created and written before anything else runs.
fn writable_check(workspace: &Path) -> Result<()> {
    std::fs::create_dir_all(workspace)
        .with_context(|| format!("cannot create {}", workspace.display()))?;
    let probe = workspace.join(format!(".nico-write-test.{}", std::process::id()));
    std::fs::write(&probe, b"probe")
        .with_context(|| format!("{} is not writable", workspace.display()))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// One real, minimal model request. This is the only proof setup accepts.
pub async fn verify_model(settings: &Settings) -> Result<Duration> {
    let choice = settings.awake_model();
    let system = "You are a connectivity check. Reply with the single word OK.";
    let messages = vec![json!({"role": "user", "content": "ping"})];
    let started = Instant::now();
    if choice.provider == "deepseek" {
        let key = auth::deepseek()?;
        model::complete(
            &settings.deepseek_base,
            &key,
            system,
            &messages,
            false,
            &choice.model,
            settings.timeout,
        )
        .await?;
    } else {
        let dir = auth::prepare()?;
        openai::Client::new(
            &settings.openai_base,
            &settings.openai_auth_base,
            dir,
            settings.timeout,
        )?
        .complete(&choice.model, &choice.effort, system, &messages, false)
        .await?;
    }
    Ok(started.elapsed())
}

/// First line of an error, for one-line status messages.
pub fn one_line(error: &anyhow::Error) -> String {
    let text = format!("{error:#}");
    text.lines().next().unwrap_or("error").trim().to_owned()
}

/// `nico setup --check`: what is missing, without asking anything.
pub fn report(ui: &Ui) -> Result<i32> {
    let config = crate::config::Config::load()?;
    non_interactive(ui, &config)
}

/// A compact greeting used by `nico chat` when it starts interactively.
pub fn chat_greeting(ui: &Ui) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(art) = art::render(ui, Mood::Awake, false) {
        lines.extend(art);
    }
    lines.push(String::new());
    lines.push(format!("  {} {}", ui.bold("Nico"), ui.dim(TAGLINE)));
    lines.push(format!(
        "  {}",
        ui.dim("Type a message and press Enter. `/exit` or Ctrl-D ends the session.")
    ));
    lines.push(String::new());
    lines
}

/// A one-line summary of Dreaming state, shared by setup and doctor.
pub fn dream_summary(settings: &Settings) -> String {
    let checkpoint = dream::load(&settings.home).unwrap_or_default();
    if !settings.dream.enabled {
        return "disabled".to_owned();
    }
    if dream::running(&settings.home).unwrap_or(false) {
        return "running now".to_owned();
    }
    if checkpoint.last_success_ms == 0 {
        "enabled, never run".to_owned()
    } else {
        format!(
            "enabled, last {}",
            crate::runtime::format_utc(checkpoint.last_success_ms)
        )
    }
}

/// Checks that a directory is usable as a workspace before anything writes.
pub fn workspace_writable(workspace: &Path) -> Result<()> {
    writable_check(workspace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tagline_and_defaults_are_stable() {
        assert_eq!(TAGLINE, "A little agent with a long memory.");
        assert_eq!(default_model("deepseek"), "deepseek-chat");
        assert_eq!(default_model("openai"), "");
    }

    #[test]
    fn errors_are_reduced_to_one_line() {
        let error = anyhow::anyhow!("first line\nsecond line");
        assert_eq!(one_line(&error), "first line");
    }

    #[test]
    fn unwritable_directories_are_reported_at_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-directory");
        std::fs::write(&file, b"x").unwrap();
        let error = writable_check(&file.join("workspace")).unwrap_err();
        assert!(error.to_string().contains("not-a-directory"), "{error}");
    }
}
