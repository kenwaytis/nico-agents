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
    auth, configure, dream,
    i18n::{self, Lang, Source, t, tr},
    ilink, model, models, openai, paths,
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
    /// How the effective language was selected before `setup` started.
    pub language_source: Source,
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
    fn label(self) -> String {
        match self {
            Self::Install => t("setup.service_plan.install"),
            Self::ConfigureOnly => t("setup.service_plan.configure_only"),
            Self::Foreground => t("setup.service_plan.foreground"),
        }
    }
}

/// What the wizard has decided so far.
struct Plan {
    workspace: PathBuf,
    home: PathBuf,
    provider: String,
    model: String,
    effort: String,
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
    let mut config = crate::config::Config::load()?;

    if !terminal.is_interactive() {
        welcome(&terminal, &ui);
        return non_interactive(&ui, &config);
    }

    let installer_lang = std::env::var("NICO_INSTALLER_LANG")
        .ok()
        .and_then(|value| Lang::parse(&value));
    let configured_lang = configure::configured("language");

    // On a fresh setup without an explicit language from the installer, `--lang`,
    // `NICO_LANG`, or `config.toml`, language selection comes first so every
    // subsequent line (including welcome and warnings) uses the chosen language.
    let persist_language = if let Some(lang) = installer_lang {
        i18n::set_current(lang);
        Some(lang)
    } else if options.language_source == Source::Default && configured_lang.is_none() {
        let chosen = step_language(&terminal, &ui)?;
        i18n::set_current(chosen);
        Some(chosen)
    } else {
        None
    };

    welcome(&terminal, &ui);

    if !config.allow_write {
        terminal.blank();
        terminal.say(format!("  {}", ui.warn(&t("setup.allow_write.warning"))));
        if !terminal.confirm(&t("setup.allow_write.confirm"), false)? {
            bail!("{}", t("setup.allow_write.cancelled"));
        }
        configure::set("allow_write", "true")?;
        config = crate::config::Config::load()?;
    }

    let mut wrote_config = false;
    if let Some(lang) = persist_language {
        configure::set("language", lang.code())?;
        config = crate::config::Config::load()?;
        wrote_config = true;
    }

    let plan = initial_plan(&config, &options)?;
    let mut setup = Setup {
        ui,
        terminal,
        config,
        plan,
        wrote_config,
    };

    // Step 1 — workspace
    setup.step_workspace(&options)?;
    // Step 2 — model and authentication
    setup.step_model(&options).await?;
    setup.step_web()?;
    // Step 3 — channel and owner
    setup.step_channel(&options).await?;
    // Step 4 — memory and dreaming
    setup.step_dream(&options).await?;
    // Step 5 — background service
    setup.step_service(&options).await?;
    // Step 6 — review
    setup.finish().await
}

fn step_language(terminal: &Terminal, ui: &Ui) -> Result<Lang> {
    terminal.blank();
    terminal.say(ui.title("Language"));
    let choices = [
        Choice::new(Lang::En.native_name()),
        Choice::new(Lang::ZhCn.native_name()),
        Choice::new(Lang::ZhTw.native_name()),
        Choice::new(Lang::Ja.native_name()),
    ];
    let index = terminal.select("Choose your language", &choices, 0)?;
    Ok(Lang::ALL.get(index).copied().unwrap_or(Lang::En))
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
        ui.title(&t("setup.welcome.title")),
        ui.dim(&format!("v{}", env!("CARGO_PKG_VERSION")))
    ));
    terminal.say(format!("  {}", ui.brand(&t("common.tagline"))));
    terminal.say("");
    terminal.say(format!("  {}", ui.dim(&t("setup.welcome.intro"))));
    terminal.say(format!("  {}", ui.dim(&t("setup.welcome.ctrl_c"))));
    if service::is_root() {
        terminal.say("");
        terminal.say(format!("  {}", ui.warn(&t("setup.welcome.root_warn"))));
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
        effort: config.effort.clone(),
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
    crate::ux::line(format!("  {}", ui.title(&t("setup.non_tty.title"))));
    crate::ux::line("");
    crate::ux::line(format!("  {}", ui.dim(&t("setup.non_tty.note"))));
    crate::ux::line("");
    let col = [
        t("setup.non_tty.row.permissions"),
        t("setup.non_tty.row.workspace"),
        t("setup.non_tty.row.credentials"),
        t("setup.non_tty.row.owner"),
        t("setup.non_tty.row.service"),
    ]
    .iter()
    .map(|text| crate::ux::display_width(text))
    .max()
    .unwrap_or(18)
    .max(18);
    if !config.allow_write {
        crate::ux::line(ui.row(
            &t("setup.non_tty.row.permissions"),
            &ui.fail(&t("setup.non_tty.permissions_blocked")),
            col,
        ));
    }
    let checks = [
        (t("setup.non_tty.row.workspace"), snapshot.workspace_ready),
        (
            t("setup.non_tty.row.credentials"),
            !snapshot.credentials.is_missing(),
        ),
        (
            t("setup.non_tty.row.owner"),
            !matches!(snapshot.owner, status::OwnerView::NotBound),
        ),
        (
            t("setup.non_tty.row.service"),
            snapshot.service == status::ServiceView::Running,
        ),
    ];
    for (name, done) in checks {
        let mark = if done {
            ui.ok(&t("setup.non_tty.ready"))
        } else {
            ui.warn(&t("setup.non_tty.missing"))
        };
        crate::ux::line(ui.row(&name, &mark, col));
    }
    crate::ux::line("");
    if config.allow_write && snapshot.service == status::ServiceView::Running {
        crate::ux::line(format!("  {}", ui.ok(&t("setup.non_tty.already_running"))));
        return Ok(0);
    }
    crate::ux::line(format!("  {}", ui.warn(&t("setup.non_tty.needs_tty"))));
    crate::ux::line("");
    crate::ux::line(format!("  {}", t("setup.non_tty.run_tty")));
    crate::ux::line(format!("    {}", ui.bold("nico setup")));
    crate::ux::line(format!("  {}", t("setup.non_tty.or_parts")));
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
        settings.effort = self.plan.effort.clone();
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
        self.terminal
            .say(self.ui.title(&t("setup.workspace.title")));
        self.terminal
            .say(format!("  {}", self.ui.dim(&t("setup.workspace.desc"))));
        let current = self.plan.workspace.clone();
        let mut chosen = current.clone();
        if options.workspace.is_none() {
            let default = current.display().to_string();
            let keep_label = t("setup.workspace.keep");
            let other_label = t("setup.workspace.choose_other");
            let index = self.terminal.select(
                &t("setup.workspace.question"),
                &[
                    Choice::new(&keep_label).hint(&default),
                    Choice::new(&other_label),
                ],
                0,
            )?;
            if index == 1 {
                let value = self
                    .terminal
                    .text(&t("setup.workspace.prompt_dir"), Some(&default))?;
                chosen = paths::expand(&value)?;
            }
        }
        if !chosen.is_absolute() {
            bail!(
                "{}",
                tr(
                    "setup.workspace.must_be_abs",
                    &[("path", &chosen.display())]
                )
            );
        }
        self.plan.workspace = chosen;

        // Create the skeleton through the existing workspace logic, which never
        // overwrites an existing document.
        let settings = self.settings();
        writable_check(&settings.workspace)?;
        let created = agent::prepare(&settings)?;
        if created.created.is_empty() {
            self.terminal
                .say(format!("  {}", self.ui.dim(&t("setup.workspace.existing"))));
        } else {
            self.terminal
                .say(format!("  {}", self.ui.ok(&t("setup.workspace.ready"))));
            self.terminal.say(format!(
                "  {}",
                self.ui.dim(&tr(
                    "setup.workspace.created",
                    &[("items", &created.created.join(", "))]
                ))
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
        self.terminal.say(self.ui.title(&t("setup.model.title")));
        let previous = self.config.provider.clone();
        if options.provider.is_none() {
            let ds_label = t("setup.provider.deepseek");
            let ds_hint = t("setup.provider.deepseek_hint");
            let oa_label = t("setup.provider.openai");
            let oa_hint = t("setup.provider.openai_hint");
            let choices = [
                Choice::new(&ds_label).hint(&ds_hint),
                Choice::new(&oa_label).hint(&oa_hint),
            ];
            let default = if self.plan.provider == "openai" { 1 } else { 0 };
            let index =
                self.terminal
                    .select(&t("setup.model.provider_question"), &choices, default)?;
            self.plan.provider = if index == 0 { "deepseek" } else { "openai" }.to_owned();
            if self.plan.provider != previous && options.model.is_none() {
                self.plan.model = default_model(&self.plan.provider);
            }
        }

        // Credentials, never replacing a working one by default.
        match self.plan.provider.as_str() {
            "deepseek" => self.deepseek_credentials()?,
            "openai" => self.openai_credentials().await?,
            other => bail!(
                "{}",
                tr("setup.model.unsupported_provider", &[("provider", &other)])
            ),
        }

        // Fetch live provider models (falling back cleanly to valid cache or manual input).
        let picked = self
            .choose_model_dynamic(
                &self.plan.provider.clone(),
                &self.plan.model.clone(),
                &self.plan.effort.clone(),
                options.model.is_some(),
            )
            .await?;
        self.plan.model = picked.0;
        let mut writes = vec![
            ("provider".to_owned(), self.plan.provider.clone()),
            ("model".to_owned(), self.plan.model.clone()),
        ];
        if let Some(effort) = picked.1 {
            self.plan.effort = effort.clone();
            writes.push(("reasoning_effort".to_owned(), effort));
        }

        self.write(&writes)?;

        // A real, minimal request: authentication and the model name are only
        // reported as working once something actually answered. Consent is asked
        // once; retries after a failure do not ask again.
        let verify = self
            .terminal
            .confirm(&t("setup.model.verify_confirm"), true)?;
        if !verify {
            self.terminal.say(format!(
                "  {}",
                self.ui.warn(&t("setup.model.verify_skipped"))
            ));
            self.plan.authenticated = false;
            return Ok(());
        }
        loop {
            let settings = self.settings();
            let spinner = Spinner::start(&self.ui, &t("setup.model.spinner"));
            let outcome = verify_model(&settings).await;
            spinner.stop();
            match outcome {
                Ok(elapsed) => {
                    self.plan.authenticated = true;
                    let secs = format!("{:.1}", elapsed.as_secs_f32());
                    self.terminal.say(format!(
                        "  {}",
                        self.ui.ok(&tr(
                            "setup.model.answered",
                            &[("model", &self.plan.model), ("secs", &secs)]
                        ))
                    ));
                    return Ok(());
                }
                Err(error) => {
                    self.terminal
                        .say(format!("  {}", self.ui.fail(&one_line(&error))));
                    let retry_lbl = t("setup.model.fail_retry");
                    let reenter_lbl = t("setup.model.fail_reenter");
                    let keep_lbl = t("setup.model.fail_keep");
                    let stop_lbl = t("setup.model.fail_stop");
                    let choice = self.terminal.select(
                        &t("setup.what_now"),
                        &[
                            Choice::new(&retry_lbl),
                            Choice::new(&reenter_lbl),
                            Choice::new(&keep_lbl),
                            Choice::new(&stop_lbl),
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
                            bail!("{}", t("setup.model.stopped"));
                        }
                    }
                }
            }
        }
    }

    fn step_web(&mut self) -> Result<()> {
        self.terminal.blank();
        self.terminal.say(self.ui.title(&t("web.label")));
        self.terminal
            .say(format!("  {}", self.ui.dim(&t("web.setup_desc"))));
        let available = auth::deepseek_present();
        let enabled = self.terminal.confirm(
            &t("web.setup_confirm"),
            self.config.web_enabled && available,
        )?;
        if enabled && !available {
            self.reenter_deepseek()?;
        }
        self.write(&[("web.enabled".to_owned(), enabled.to_string())])?;
        self.terminal.say(format!(
            "  {}",
            t(status::WebView::detect(self.config.web_enabled).detail_key())
        ));
        Ok(())
    }

    fn deepseek_credentials(&mut self) -> Result<()> {
        if auth::deepseek_present() {
            let keep_lbl = t("setup.deepseek.keep");
            let new_lbl = t("setup.deepseek.enter_new");
            let index = self.terminal.select(
                &t("setup.deepseek.already_stored"),
                &[Choice::new(&keep_lbl), Choice::new(&new_lbl)],
                0,
            )?;
            if index == 0 {
                return Ok(());
            }
        }
        self.reenter_deepseek()
    }

    fn reenter_deepseek(&mut self) -> Result<()> {
        let key = self.terminal.secret(&t("setup.deepseek.secret_prompt"))?;
        auth::save_deepseek(&key)?;
        self.terminal
            .say(format!("  {}", self.ui.ok(&t("setup.deepseek.saved"))));
        Ok(())
    }

    async fn openai_credentials(&mut self) -> Result<()> {
        if auth::openai_present() {
            let keep_lbl = t("setup.openai.keep");
            let again_lbl = t("setup.openai.sign_in_again");
            let index = self.terminal.select(
                &t("setup.openai.already_stored"),
                &[Choice::new(&keep_lbl), Choice::new(&again_lbl)],
                0,
            )?;
            if index == 0 {
                return Ok(());
            }
        }
        self.terminal
            .say(format!("  {}", self.ui.dim(&t("setup.openai.device_note"))));
        openai::login()
            .await
            .with_context(|| t("setup.openai.failed"))?;
        self.terminal
            .say(format!("  {}", self.ui.ok(&t("setup.openai.authorized"))));
        Ok(())
    }

    async fn choose_model_dynamic(
        &self,
        provider: &str,
        current_model: &str,
        current_effort: &str,
        model_fixed: bool,
    ) -> Result<(String, Option<String>)> {
        let settings = self.settings();
        let spinner = Spinner::start(&self.ui, &t("setup.model.fetching_catalog"));
        let catalog = models::discover_for_picker(&settings, provider).await;
        spinner.stop();

        if let Some(err) = &catalog.refresh_error {
            if !catalog.models.is_empty() {
                self.terminal.say(format!(
                    "  {}",
                    self.ui.warn(&tr(
                        "setup.model.catalog_cached_fallback",
                        &[("error", err)]
                    ))
                ));
            } else {
                self.terminal.say(format!(
                    "  {}",
                    self.ui.warn(&tr(
                        "setup.model.catalog_manual_fallback",
                        &[("error", err)]
                    ))
                ));
            }
        }

        let selected_model = if model_fixed && !current_model.trim().is_empty() {
            current_model.to_owned()
        } else {
            let candidates = picker_candidates(&catalog.models, current_model);
            if candidates.is_empty() {
                let default = if current_model.trim().is_empty() {
                    let fallback = default_model(provider);
                    (!fallback.is_empty()).then_some(fallback)
                } else {
                    Some(current_model.to_owned())
                };
                let prompt = if provider == "openai" {
                    t("setup.model.name_openai")
                } else {
                    t("setup.model.name_default")
                };
                self.terminal.text(&prompt, default.as_deref())?
            } else {
                let manual_label = t("setup.model.manual_choice");
                let mut choices: Vec<Choice<'_>> = candidates
                    .iter()
                    .map(|(id, hint)| {
                        if hint.is_empty() {
                            Choice::new(id.as_str())
                        } else {
                            Choice::new(id.as_str()).hint(hint.as_str())
                        }
                    })
                    .collect();
                choices.push(Choice::new(&manual_label));
                let default_idx = candidates
                    .iter()
                    .position(|(id, _)| id.eq_ignore_ascii_case(current_model.trim()))
                    .unwrap_or(0);
                let picked_idx = self.terminal.select(
                    &t("setup.model.select_question"),
                    &choices,
                    default_idx,
                )?;
                if picked_idx == candidates.len() {
                    let default = (!current_model.trim().is_empty()).then_some(current_model);
                    let prompt = if provider == "openai" {
                        t("setup.model.name_openai")
                    } else {
                        t("setup.model.name_default")
                    };
                    self.terminal.text(&prompt, default)?
                } else {
                    candidates[picked_idx].0.clone()
                }
            }
        };

        // Offer reasoning effort selection when the chosen model advertises supported levels.
        let selected_effort = if let Some(entry) = catalog
            .models
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(&selected_model))
            && let Some(efforts) = &entry.reasoning_efforts
            && !efforts.is_empty()
        {
            let default_effort_lbl = t("setup.model.effort_default_hint");
            let choices: Vec<Choice<'_>> = efforts
                .iter()
                .map(|level| {
                    if entry
                        .default_reasoning_effort
                        .as_deref()
                        .is_some_and(|d| d.eq_ignore_ascii_case(level))
                    {
                        Choice::new(level.as_str()).hint(&default_effort_lbl)
                    } else {
                        Choice::new(level.as_str())
                    }
                })
                .collect();
            let default_idx = efforts
                .iter()
                .position(|l| l.eq_ignore_ascii_case(current_effort))
                .or_else(|| {
                    entry
                        .default_reasoning_effort
                        .as_deref()
                        .and_then(|def| efforts.iter().position(|l| l.eq_ignore_ascii_case(def)))
                })
                .unwrap_or(0);
            let idx = self.terminal.select(
                &tr("setup.model.effort_question", &[("model", &selected_model)]),
                &choices,
                default_idx,
            )?;
            Some(efforts[idx].clone())
        } else {
            None
        };

        Ok((selected_model, selected_effort))
    }

    // --- step 3 -----------------------------------------------------------
    async fn step_channel(&mut self, options: &Options) -> Result<()> {
        self.terminal.blank();
        self.terminal.say(self.ui.title(&t("setup.channel.title")));
        if options.terminal_only {
            self.plan.channel = Channel::Terminal;
        } else {
            let wx_label = t("setup.channel.wechat");
            let wx_hint = t("setup.channel.wechat_hint");
            let term_label = t("setup.channel.terminal");
            let term_hint = t("setup.channel.terminal_hint");
            let index = self.terminal.select(
                &t("setup.channel.question"),
                &[
                    Choice::new(&wx_label).hint(&wx_hint),
                    Choice::new(&term_label).hint(&term_hint),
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
                self.ui.dim(&t("setup.channel.terminal_note"))
            ));
            return Ok(());
        }
        loop {
            let keep = if auth::ilink_present() {
                let keep_lbl = t("setup.wechat.keep");
                let scan_lbl = t("setup.wechat.scan_new");
                self.terminal.select(
                    &t("setup.wechat.already_bound"),
                    &[Choice::new(&keep_lbl), Choice::new(&scan_lbl)],
                    0,
                )? == 0
            } else {
                false
            };
            if keep {
                self.plan.owner_bound = true;
                self.terminal
                    .say(format!("  {}", self.ui.ok(&t("setup.wechat.kept"))));
                break;
            }
            self.terminal
                .say(format!("  {}", self.ui.dim(&t("setup.wechat.scan_note"))));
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
                        self.terminal
                            .say(format!("  {}", self.ui.ok(&t("setup.wechat.authorized"))));
                        if self.plan.owner_changed {
                            self.terminal.say(format!(
                                "  {}",
                                self.ui.warn(&t("setup.wechat.owner_changed"))
                            ));
                        }
                    } else {
                        self.terminal.say(format!(
                            "  {}",
                            self.ui.fail(&t("setup.wechat.no_owner_binding"))
                        ));
                    }
                    break;
                }
                Err(error) => {
                    self.terminal
                        .say(format!("  {}", self.ui.fail(&one_line(&error))));
                    let retry_lbl = t("setup.wechat.fail_retry");
                    let term_lbl = t("setup.wechat.fail_terminal");
                    let stop_lbl = t("setup.model.fail_stop");
                    let choice = self.terminal.select(
                        &t("setup.what_now"),
                        &[
                            Choice::new(&retry_lbl),
                            Choice::new(&term_lbl),
                            Choice::new(&stop_lbl),
                        ],
                        0,
                    )?;
                    match choice {
                        0 => continue,
                        1 => {
                            self.plan.channel = Channel::Terminal;
                            break;
                        }
                        _ => bail!("{}", t("setup.wechat.stopped")),
                    }
                }
            }
        }
        Ok(())
    }

    // --- step 4 -----------------------------------------------------------
    async fn step_dream(&mut self, options: &Options) -> Result<()> {
        self.terminal.blank();
        self.terminal.say(self.ui.title(&t("setup.dream.title")));
        self.terminal
            .say(format!("  {}", self.ui.dim(&t("setup.dream.desc_1"))));
        self.terminal
            .say(format!("  {}", self.ui.dim(&t("setup.dream.desc_2"))));
        let enabled = if options.no_dream {
            false
        } else {
            self.terminal
                .confirm(&t("setup.dream.confirm"), self.config.dream.enabled)?
        };
        self.plan.dream_enabled = enabled;
        let mut values = vec![("dream.enabled".to_owned(), enabled.to_string())];
        let mut clear_overrides = true;
        if enabled {
            let inherit = self.terminal.confirm(
                &t("setup.dream.inherit_confirm"),
                self.plan.dream_model.is_none(),
            )?;
            if !inherit {
                clear_overrides = false;
                let ds_label = t("setup.provider.deepseek");
                let oa_label = t("setup.provider.openai");
                let choices = [Choice::new(&ds_label), Choice::new(&oa_label)];
                let default = if self.plan.provider == "openai" { 1 } else { 0 };
                let index =
                    self.terminal
                        .select(&t("setup.dream.provider_question"), &choices, default)?;
                let provider = if index == 0 { "deepseek" } else { "openai" }.to_owned();
                let current_dream_model = self.config.dream.model.clone().unwrap_or_else(|| {
                    if provider == self.plan.provider {
                        self.plan.model.clone()
                    } else {
                        default_model(&provider)
                    }
                });
                let current_dream_effort = self
                    .config
                    .dream
                    .effort
                    .clone()
                    .unwrap_or_else(|| self.plan.effort.clone());
                let (model, effort) = self
                    .choose_model_dynamic(
                        &provider,
                        &current_dream_model,
                        &current_dream_effort,
                        false,
                    )
                    .await?;
                self.plan.dream_model = Some((provider.clone(), model.clone()));
                values.push(("dream.provider".to_owned(), provider));
                values.push(("dream.model".to_owned(), model));
                if let Some(effort) = effort {
                    values.push(("dream.reasoning_effort".to_owned(), effort));
                }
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
            configure::unset("dream.reasoning_effort")?;
            self.config = crate::config::Config::load()?;
        }
        self.terminal.say(format!(
            "  {}",
            self.ui.ok(&if enabled {
                t("setup.dream.enabled_msg")
            } else {
                t("setup.dream.disabled_msg")
            })
        ));
        Ok(())
    }

    // --- step 5 -----------------------------------------------------------
    async fn step_service(&mut self, options: &Options) -> Result<()> {
        self.terminal.blank();
        self.terminal.say(self.ui.title(&t("setup.service.title")));
        let availability = service::availability();
        if let Availability::Unsupported(reason) = &availability {
            self.terminal.say(format!(
                "  {}",
                self.ui
                    .warn(availability.localized().as_deref().unwrap_or(reason))
            ));
            self.plan.service = ServicePlan::Foreground;
            self.terminal.say(format!(
                "  {}",
                self.ui.dim(&t("setup.service.unsupported_hint"))
            ));
            return Ok(());
        }
        self.terminal
            .say(format!("  {}", self.ui.dim(&t("setup.service.desc"))));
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
                self.ui.warn(&t("setup.service.already_running"))
            ));
        }
        let choice = if options.no_service {
            1
        } else {
            let install_lbl = if self.plan.service_was_active {
                t("setup.service.choice_restart")
            } else {
                t("setup.service.choice_install")
            };
            let hint_lbl = t("setup.service.choice_hint");
            let conf_lbl = t("setup.service.choice_configure_only");
            let fg_lbl = t("setup.service.choice_foreground");
            self.terminal.select(
                &t("setup.service.question"),
                &[
                    Choice::new(&install_lbl).hint(&hint_lbl),
                    Choice::new(&conf_lbl),
                    Choice::new(&fg_lbl),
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
                self.ui.dim(&match self.plan.service {
                    ServicePlan::ConfigureOnly => t("setup.service.later_configure"),
                    _ => t("setup.service.later_foreground"),
                })
            ));
            // Leaving a running process on the previous configuration is allowed,
            // but it must not be reported as if the new one were live.
            if self.plan.service_was_active && self.wrote_config {
                self.plan.restart_required = true;
                self.terminal.say(format!(
                    "  {}",
                    self.ui.warn(&t("setup.service.restart_required"))
                ));
            }
            return Ok(());
        }

        let binary = std::env::current_exe().with_context(|| t("setup.service.no_binary"))?;
        let installation = Installation::detect(binary.canonicalize().unwrap_or(binary))?;
        let spinner = Spinner::start(&self.ui, &t("setup.service.spinner"));
        let result = install_and_start(&installation, self.plan.service_was_active);
        spinner.stop();
        match result {
            Ok(status) => {
                self.plan.service_running = status.is_active();
                self.terminal.say(format!(
                    "  {}",
                    self.ui.ok(&if self.plan.service_running {
                        t("setup.service.installed_running")
                    } else {
                        t("setup.service.installed_starting")
                    })
                ));
            }
            Err(error) => {
                self.terminal
                    .say(format!("  {}", self.ui.fail(&one_line(&error))));
                self.plan.service = ServicePlan::ConfigureOnly;
                self.plan.service_running = false;
                self.terminal.say(format!(
                    "  {}",
                    self.ui.dim(&t("setup.service.install_failed_hint"))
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
                        self.ui.warn(&t("setup.service.linger_off"))
                    ));
                    if self
                        .terminal
                        .confirm(&t("setup.service.linger_confirm"), true)?
                    {
                        match service::enable_linger() {
                            Ok(()) => {
                                self.terminal.say(format!(
                                    "  {}",
                                    self.ui.ok(&t("setup.service.linger_enabled"))
                                ));
                                self.plan.linger_note =
                                    Some(t("setup.service.linger_note_enabled"));
                            }
                            Err(error) => {
                                self.terminal
                                    .say(format!("  {}", self.ui.warn(&one_line(&error))));
                                self.plan.linger_note = Some(t("setup.service.linger_note_manual"));
                            }
                        }
                    } else {
                        self.plan.linger_note = Some(t("setup.service.linger_note_manual"));
                    }
                }
                Ok(None) => {
                    self.plan.linger_note = Some(t("setup.service.linger_note_unknown"));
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
        let column = [
            t("setup.summary.row.language"),
            t("setup.summary.row.workspace"),
            t("setup.summary.row.provider"),
            t("setup.summary.row.model"),
            t("setup.summary.row.credentials"),
            t("setup.summary.row.wechat"),
            t("setup.summary.row.dreaming"),
            t("setup.summary.row.service"),
            t("setup.summary.row.owner"),
            t("setup.summary.row.boot"),
            t("setup.summary.row.config"),
        ]
        .iter()
        .map(|text| crate::ux::display_width(text))
        .max()
        .unwrap_or(15)
        .max(15);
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
            .say(format!("  {}", self.ui.title(&t("setup.summary.title"))));
        self.terminal.say("");
        let active_lang = i18n::current();
        self.terminal.say(self.ui.row(
            &t("setup.summary.row.language"),
            &format!("{} ({})", active_lang.native_name(), active_lang.code()),
            column,
        ));
        self.terminal.say(self.ui.row(
            &t("setup.summary.row.workspace"),
            &self.plan.workspace.display().to_string(),
            column,
        ));
        self.terminal.say(self.ui.row(
            &t("setup.summary.row.provider"),
            &status::provider_name_localized(&self.plan.provider),
            column,
        ));
        self.terminal.say(
            self.ui
                .row(&t("setup.summary.row.model"), &self.plan.model, column),
        );
        self.terminal.say(self.ui.row(
            &t("setup.summary.row.credentials"),
            &if self.plan.authenticated {
                t("setup.summary.cred_verified")
            } else {
                t("setup.summary.cred_unverified")
            },
            column,
        ));
        self.terminal.say(self.ui.row(
            &t("setup.summary.row.wechat"),
            &match (self.plan.channel, self.plan.owner_bound) {
                (Channel::Terminal, _) => t("setup.summary.wechat_terminal"),
                (Channel::WeChat, true) => t("setup.summary.wechat_bound"),
                (Channel::WeChat, false) => t("setup.summary.wechat_none"),
            },
            column,
        ));
        let dreaming = if !self.plan.dream_enabled {
            t("status.dream.disabled")
        } else if let Some((provider, model)) = &self.plan.dream_model {
            tr(
                "setup.summary.dream_custom",
                &[
                    ("provider", &status::provider_name_localized(provider)),
                    ("model", model),
                ],
            )
        } else {
            t("setup.summary.dream_same")
        };
        self.terminal.say(
            self.ui
                .row(&t("setup.summary.row.dreaming"), &dreaming, column),
        );
        let service_label = if self.plan.restart_required {
            t("setup.summary.service_restart_req")
        } else {
            self.plan.service.label()
        };
        self.terminal.say(
            self.ui
                .row(&t("setup.summary.row.service"), &service_label, column),
        );
        if self.plan.owner_changed {
            self.terminal.say(self.ui.row(
                &t("setup.summary.row.owner"),
                &t("setup.summary.owner_changed"),
                column,
            ));
        }
        if let Some(note) = &self.plan.linger_note {
            self.terminal
                .say(self.ui.row(&t("setup.summary.row.boot"), note, column));
        }
        self.terminal.say(self.ui.row(
            &t("setup.summary.row.config"),
            &paths::config_file()?.display().to_string(),
            column,
        ));
        self.terminal.blank();
        if self.plan.service_running {
            self.terminal.say(format!(
                "  {}",
                self.ui.bold(&self.ui.brand(&t("setup.summary.awake")))
            ));
        } else {
            self.terminal.say(format!(
                "  {}",
                self.ui.warn(&t("setup.summary.not_running"))
            ));
        }
        self.terminal.blank();
        if self.plan.channel == Channel::WeChat
            && self.plan.owner_bound
            && self.plan.service_running
        {
            self.terminal.say(format!(
                "  {}",
                self.ui.dim(&t("setup.summary.wechat_hello"))
            ));
        }
        self.terminal
            .say(format!("  {}", self.ui.dim(&t("setup.summary.next"))));
        self.terminal.blank();
        self.terminal
            .say(format!("  {}", self.ui.brand(&t("setup.summary.farewell"))));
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
            "{}",
            tr(
                "setup.service.not_stayed_active",
                &[("active", &status.active_state), ("sub", &status.sub_state)]
            )
        ),
        None => bail!("{}", t("setup.service.unit_missing")),
    }
}

/// Confirms the directory can be created and written before anything else runs.
fn writable_check(workspace: &Path) -> Result<()> {
    std::fs::create_dir_all(workspace).with_context(|| {
        tr(
            "common.err.cannot_create",
            &[("path", &workspace.display())],
        )
    })?;
    let probe = workspace.join(format!(".nico-write-test.{}", std::process::id()));
    std::fs::write(&probe, b"probe").with_context(|| {
        tr(
            "setup.workspace.not_writable",
            &[("path", &workspace.display())],
        )
    })?;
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
    lines.push(format!(
        "  {} {}",
        ui.bold("Nico"),
        ui.dim(&t("common.tagline"))
    ));
    lines.push(format!("  {}", ui.dim(&t("chat.greeting_hint"))));
    lines.push(String::new());
    lines
}

/// A one-line summary of Dreaming state, shared by setup and doctor.
pub fn dream_summary(settings: &Settings) -> String {
    dream_summary_in(i18n::current(), settings)
}

pub fn dream_summary_in(lang: Lang, settings: &Settings) -> String {
    let checkpoint = dream::load(&settings.home).unwrap_or_default();
    if !settings.dream.enabled {
        return i18n::t_in(lang, "setup.dream_summary.disabled");
    }
    if dream::running(&settings.home).unwrap_or(false) {
        return i18n::t_in(lang, "setup.dream_summary.running");
    }
    if checkpoint.last_success_ms == 0 {
        i18n::t_in(lang, "setup.dream_summary.never")
    } else {
        i18n::tr_in(
            lang,
            "setup.dream_summary.last",
            &[(
                "time",
                &crate::runtime::format_utc(checkpoint.last_success_ms),
            )],
        )
    }
}

/// Builds selectable `(model_id, capability_hint)` entries from a discovered
/// provider catalog, keeping available models plus any currently configured hidden model.
pub fn picker_candidates(
    catalog: &[models::CatalogModelEntry],
    current_model: &str,
) -> Vec<(String, String)> {
    let current = current_model.trim();
    catalog
        .iter()
        .filter(|entry| {
            entry.availability == models::ModelAvailability::Available
                || entry.availability == models::ModelAvailability::Unknown
                || (entry.availability == models::ModelAvailability::Hidden
                    && !current.is_empty()
                    && entry.id.eq_ignore_ascii_case(current))
        })
        .map(|entry| {
            let mut parts = Vec::new();
            if let Some(name) = &entry.display_name
                && !name.eq_ignore_ascii_case(&entry.id)
            {
                parts.push(name.clone());
            }
            if let Some(cw) = entry.context_window_tokens {
                parts.push(format!("{} ctx", models::format_tokens_compact(cw)));
            }
            if entry.image_support() == model::ImageSupport::Supported {
                parts.push("image".to_owned());
            }
            if let Some(efforts) = &entry.reasoning_efforts
                && !efforts.is_empty()
            {
                parts.push(format!("effort: {}", efforts.join("/")));
            }
            (entry.id.clone(), parts.join(" · "))
        })
        .collect()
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
