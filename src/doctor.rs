//! `nico doctor`: a non-destructive check of the installation.
//!
//! The point is to answer "where is it broken?" without changing anything. Every
//! check reports one of four levels and, when something is wrong, the exact
//! command that is likely to fix it. Nothing is repaired automatically and
//! nothing touches the network unless `--network` is passed (which costs a
//! little model quota, so it is never the default).

use crate::{
    auth::{self, ModelCredential},
    configure, dream,
    i18n::{self, Lang, key, t, tn, tr},
    service::{self, Availability},
    setup,
    status::{self, ChannelView, ServiceView},
    ux::{Accent, Ui},
};
use anyhow::Result;
use std::fmt::Display;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
    Info,
}

#[derive(Clone, Debug)]
pub struct Check {
    pub section: &'static str,
    pub name: String,
    pub level: Level,
    pub detail: String,
    pub advice: Option<String>,
    display_name: Option<String>,
    display_detail: Option<String>,
    display_advice: Option<String>,
}

pub struct Report {
    pub checks: Vec<Check>,
}

fn t_both(key: &str) -> (String, String) {
    (i18n::t_in(Lang::En, key), i18n::t(key))
}

fn tr_both(key: &str, args: &[(&str, &dyn Display)]) -> (String, String) {
    (i18n::tr_in(Lang::En, key, args), i18n::tr(key, args))
}

fn tn_both(key: &str, count: u64, args: &[(&str, &dyn Display)]) -> (String, String) {
    (
        i18n::tn_in(Lang::En, key, count, args),
        i18n::tn_in(i18n::current(), key, count, args),
    )
}

impl Report {
    fn new() -> Self {
        Self { checks: Vec::new() }
    }
    #[cfg_attr(not(test), allow(dead_code))]
    fn push(
        &mut self,
        section: &'static str,
        name: impl Into<String>,
        level: Level,
        detail: impl Into<String>,
    ) -> &mut Self {
        self.checks.push(Check {
            section,
            name: name.into(),
            level,
            detail: detail.into(),
            advice: None,
            display_name: None,
            display_detail: None,
            display_advice: None,
        });
        self
    }
    fn push_loc(
        &mut self,
        section: &'static str,
        name_key: &str,
        level: Level,
        detail: (String, String),
    ) -> &mut Self {
        self.checks.push(Check {
            section,
            name: i18n::t_in(Lang::En, name_key),
            level,
            detail: detail.0,
            advice: None,
            display_name: Some(i18n::t(name_key)),
            display_detail: Some(detail.1),
            display_advice: None,
        });
        self
    }
    #[cfg_attr(not(test), allow(dead_code))]
    fn advice(&mut self, advice: impl Into<String>) -> &mut Self {
        if let Some(last) = self.checks.last_mut() {
            last.advice = Some(advice.into());
        }
        self
    }
    fn advice_loc(&mut self, advice: (String, String)) -> &mut Self {
        if let Some(last) = self.checks.last_mut() {
            last.advice = Some(advice.0);
            last.display_advice = Some(advice.1);
        }
        self
    }
    pub fn failures(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.level == Level::Fail)
            .count()
    }
    pub fn warnings(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.level == Level::Warn)
            .count()
    }
}

/// Runs every check; `network` adds the real model request.
pub async fn run(ui: &Ui, network: bool) -> Result<Report> {
    let mut report = Report::new();
    let config = crate::config::Config::load();

    // --- host -------------------------------------------------------------
    let platform = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    report.push_loc(
        "host",
        key("doctor.check.platform"),
        Level::Info,
        (platform.clone(), platform),
    );
    if cfg!(target_env = "musl") {
        report.push_loc(
            "host",
            key("doctor.check.libc"),
            Level::Ok,
            t_both("doctor.detail.libc_musl"),
        );
    } else if cfg!(unix) {
        report.push_loc(
            "host",
            key("doctor.check.libc"),
            Level::Info,
            t_both("doctor.detail.libc_dynamic"),
        );
    }

    if service::is_root() {
        report
            .push_loc(
                "host",
                key("doctor.check.account"),
                Level::Warn,
                t_both("doctor.detail.root"),
            )
            .advice_loc(t_both("doctor.advice.root"));
    }

    // --- binary -----------------------------------------------------------
    let binary = std::env::current_exe().ok();
    match &binary {
        Some(path) => {
            let p = path.display().to_string();
            report.push_loc(
                "binary",
                key("doctor.check.path"),
                Level::Info,
                (p.clone(), p),
            );
            // `nico` must resolve to this very file; a symlink in another PATH
            // directory (root's `/usr/local/bin/nico`) counts.
            let real = path.canonicalize().ok();
            let in_path = real.is_some()
                && std::env::var_os("PATH").is_some_and(|value| {
                    std::env::split_paths(&value).any(|dir| {
                        ["nico", "nico-agents"]
                            .iter()
                            .any(|name| dir.join(name).canonicalize().ok() == real)
                    })
                });
            if in_path {
                report.push_loc(
                    "binary",
                    key("doctor.check.in_path"),
                    Level::Ok,
                    t_both("common.yes"),
                );
            } else {
                let dir_disp = path.parent().unwrap_or(Path::new(".")).display();
                let bin_disp = path.display();
                report
                    .push_loc(
                        "binary",
                        key("doctor.check.in_path"),
                        Level::Warn,
                        tr_both("doctor.detail.not_in_path", &[("dir", &dir_disp)]),
                    )
                    .advice_loc(tr_both(
                        "doctor.advice.not_in_path",
                        &[("dir", &dir_disp), ("bin", &bin_disp)],
                    ));
            }
        }
        None => {
            report.push_loc(
                "binary",
                key("doctor.check.path"),
                Level::Fail,
                t_both("doctor.detail.no_binary_path"),
            );
        }
    }
    let ver = format!("v{}", env!("CARGO_PKG_VERSION"));
    report.push_loc(
        "binary",
        key("doctor.check.version"),
        Level::Info,
        (ver.clone(), ver),
    );

    // --- configuration ----------------------------------------------------
    match &config {
        Ok(config) => {
            if config.path.exists() {
                let p = config.path.display().to_string();
                report.push_loc(
                    "config",
                    key("doctor.check.file"),
                    Level::Ok,
                    (p.clone(), p),
                );
            } else {
                let p = config.path.display();
                report
                    .push_loc(
                        "config",
                        key("doctor.check.file"),
                        Level::Warn,
                        tr_both("doctor.detail.missing_file", &[("path", &p)]),
                    )
                    .advice_loc(t_both("doctor.advice.run_setup"));
            }
            let pm = format!("{} / {}", config.provider, config.model);
            report.push_loc(
                "config",
                key("doctor.check.provider"),
                Level::Info,
                (pm.clone(), pm),
            );
            let web = crate::status::WebView::detect(config.web_enabled);
            let check =
                report.push_loc("config", "web.label", Level::Info, t_both(web.detail_key()));
            if web == crate::status::WebView::MissingCredential {
                check.advice_loc(t_both("web.advice"));
            }
            if !config.allow_write {
                report
                    .push_loc(
                        "config",
                        key("doctor.check.permissions"),
                        Level::Fail,
                        t_both("doctor.detail.allow_write_false"),
                    )
                    .advice_loc(t_both("doctor.advice.allow_write_false"));
            }
            let settings = crate::agent::Settings::from_config(config);
            let now = crate::runtime::now_ms();
            let caps = crate::models::resolve_capabilities_offline(
                &settings,
                &config.provider,
                &config.model,
                true,
                now,
            );
            let win_detail = if let Some(eff) = caps.effective_context_window_tokens {
                format!(
                    "{} tokens (effective {}, {})",
                    caps.context_window_tokens,
                    eff,
                    caps.window_source.as_str()
                )
            } else {
                format!(
                    "{} tokens ({})",
                    caps.context_window_tokens,
                    caps.window_source.as_str()
                )
            };
            let win_level = if caps.window_source
                == crate::context::ContextWindowSource::FallbackConservative
            {
                Level::Warn
            } else {
                Level::Ok
            };
            let check = report.push_loc(
                "config",
                key("doctor.check.context_window"),
                win_level,
                (win_detail.clone(), win_detail),
            );
            if caps.window_source == crate::context::ContextWindowSource::FallbackConservative {
                check.advice_loc(t_both("doctor.advice.context_window_fallback"));
            }
            if let Some(explicit) = config.context.window_tokens {
                let provider_insp =
                    crate::models::inspect_provider_offline(&settings, &config.provider, now);
                let provider_window = provider_insp
                    .cache
                    .as_ref()
                    .filter(|_| {
                        matches!(
                            provider_insp.status,
                            crate::models::CacheStatus::Fresh | crate::models::CacheStatus::Stale
                        )
                    })
                    .and_then(|c| c.find_model(&config.model))
                    .and_then(|m| m.context_window_tokens);
                match provider_window {
                    Some(pw) if pw == explicit => {
                        report
                            .push_loc(
                                "config",
                                key("doctor.check.window_override"),
                                Level::Info,
                                tr_both(
                                    "doctor.detail.window_override_matches",
                                    &[("window", &explicit)],
                                ),
                            )
                            .advice_loc(t_both("doctor.advice.window_override_auto"));
                    }
                    Some(pw) => {
                        report
                            .push_loc(
                                "config",
                                key("doctor.check.window_override"),
                                Level::Warn,
                                tr_both(
                                    "doctor.detail.window_override_conflict",
                                    &[("override", &explicit), ("provider", &pw)],
                                ),
                            )
                            .advice_loc(t_both("doctor.advice.window_override_auto"));
                    }
                    None if explicit < 8_192 => {
                        report
                            .push_loc(
                                "config",
                                key("doctor.check.window_override"),
                                Level::Warn,
                                tr_both(
                                    "doctor.detail.window_override_suspicious",
                                    &[("window", &explicit)],
                                ),
                            )
                            .advice_loc(t_both("doctor.advice.window_override_auto"));
                    }
                    None => {
                        report
                            .push_loc(
                                "config",
                                key("doctor.check.window_override"),
                                Level::Info,
                                tr_both(
                                    "doctor.detail.window_override_manual",
                                    &[("window", &explicit)],
                                ),
                            )
                            .advice_loc(t_both("doctor.advice.window_override_auto"));
                    }
                }
            }
            if !config.deprecated_keys.is_empty() {
                let joined = config.deprecated_keys.join(", ");
                report
                    .push_loc(
                        "config",
                        key("doctor.check.legacy_config"),
                        Level::Info,
                        tr_both("doctor.detail.legacy_config", &[("keys", &joined)]),
                    )
                    .advice_loc(t_both("doctor.advice.legacy_config"));
            }
        }
        Err(error) => {
            let line = setup::one_line(error);
            report
                .push_loc(
                    "config",
                    key("doctor.check.file"),
                    Level::Fail,
                    (line.clone(), line),
                )
                .advice_loc(t_both("doctor.advice.config_edit"));
        }
    }

    if let Ok(config) = &config {
        // --- directories --------------------------------------------------
        check_directory(
            &mut report,
            "state",
            i18n::key("doctor.check.state_dir"),
            &config.home,
        );
        check_directory(
            &mut report,
            "workspace",
            i18n::key("doctor.check.workspace"),
            &config.workspace,
        );
        match auth::directory() {
            Ok(dir) => {
                check_directory(
                    &mut report,
                    "credentials",
                    i18n::key("doctor.check.cred_dir"),
                    &dir,
                );
                check_permissions(&mut report, &dir, true);
            }
            Err(error) => {
                let line = setup::one_line(&error);
                report.push_loc(
                    "credentials",
                    key("doctor.check.directory"),
                    Level::Fail,
                    (line.clone(), line),
                );
            }
        }
        check_permissions(&mut report, &config.path, false);

        // --- workspace ----------------------------------------------------
        let docs = ["AGENTS.md", "SOUL.md", "USER.md", "MEMORY.md", "DREAM.md"];
        let missing: Vec<&str> = docs
            .iter()
            .copied()
            .filter(|name| !config.workspace.join(name).is_file())
            .collect();
        if missing.is_empty() {
            report.push_loc(
                "workspace",
                key("doctor.check.core_docs"),
                Level::Ok,
                t_both("doctor.detail.all_docs"),
            );
        } else {
            let joined = missing.join(", ");
            report
                .push_loc(
                    "workspace",
                    key("doctor.check.core_docs"),
                    Level::Warn,
                    tr_both("doctor.detail.missing_docs", &[("docs", &joined)]),
                )
                .advice_loc(t_both("doctor.advice.workspace_init"));
        }
        let legacy_docs = crate::workspace::legacy_tool_references(&config.workspace);
        if !legacy_docs.is_empty() {
            let joined = legacy_docs.join(", ");
            report
                .push_loc(
                    "workspace",
                    key("doctor.check.tool_guidance"),
                    Level::Warn,
                    tn_both(
                        "doctor.detail.legacy_docs",
                        legacy_docs.len() as u64,
                        &[("docs", &joined)],
                    ),
                )
                .advice_loc(t_both("doctor.advice.legacy_docs"));
        }
        if config.sessions.is_dir() {
            let records = crate::session::list(&config.sessions).unwrap_or_default();
            let bytes: u64 = records.iter().map(|entry| entry.bytes).sum();
            let size = status::bytes(bytes);
            report.push_loc(
                "workspace",
                key("doctor.check.sessions"),
                Level::Info,
                tn_both(
                    "doctor.detail.sessions",
                    records.len() as u64,
                    &[("size", &size)],
                ),
            );
        }
        if crate::workspace::dream_guidance_is_pre_v05(&config.workspace) {
            report.push_loc(
                "workspace",
                key("doctor.check.dream_guidance"),
                Level::Info,
                t_both("doctor.detail.dream_guidance_pre_v05"),
            );
        }

        // --- skills -------------------------------------------------------
        if let Ok(catalog) =
            crate::skills::discover(&config.workspace, &config.home, &config.skills.extra_dirs)
        {
            let active = catalog.active_skills().len();
            let total = catalog.skills.len();
            let disabled = catalog.disabled_count();
            report.push_loc(
                "skills",
                key("doctor.check.skills_summary"),
                if total == 0 { Level::Info } else { Level::Ok },
                tr_both(
                    "doctor.detail.skills_summary",
                    &[
                        ("active", &active),
                        ("total", &total),
                        ("disabled", &disabled),
                    ],
                ),
            );
            if !catalog.conflicts.is_empty() {
                let names: Vec<&str> = catalog.conflicts.iter().map(|c| c.name.as_str()).collect();
                let joined = names.join(", ");
                report
                    .push_loc(
                        "skills",
                        key("doctor.check.skills_conflicts"),
                        Level::Warn,
                        tn_both(
                            "doctor.detail.skills_conflicts",
                            catalog.conflicts.len() as u64,
                            &[("names", &joined)],
                        ),
                    )
                    .advice_loc(t_both("doctor.advice.skills_conflicts"));
            }
            let invalid = catalog.invalid_count();
            if invalid > 0 {
                report
                    .push_loc(
                        "skills",
                        key("doctor.check.skills_invalid"),
                        Level::Warn,
                        tn_both("doctor.detail.skills_invalid", invalid as u64, &[]),
                    )
                    .advice_loc(t_both("doctor.advice.skills_validate"));
            }
            let legacy = catalog.legacy_count();
            if legacy > 0 {
                report
                    .push_loc(
                        "skills",
                        key("doctor.check.skills_legacy"),
                        Level::Warn,
                        tn_both("doctor.detail.skills_legacy", legacy as u64, &[]),
                    )
                    .advice_loc(t_both("doctor.advice.skills_migrate"));
            }
            if !catalog.source_warnings.is_empty() {
                let first = catalog.source_warnings[0].message.clone();
                report.push_loc(
                    "skills",
                    key("doctor.check.skills_sources"),
                    Level::Warn,
                    (first.clone(), first),
                );
            }
        }

        // --- credentials --------------------------------------------------
        // The wording matches `status`: a stored key is not an authenticated
        // one, and only an unexpired access token is evidence on its own.
        let credential = auth::model_credential(&config.provider);
        let (level, advice) = match &credential {
            ModelCredential::Missing | ModelCredential::Reauthorize => (Level::Fail, true),
            ModelCredential::Stored
            | ModelCredential::AccessToken { .. }
            | ModelCredential::RefreshOnUse => (Level::Ok, false),
        };
        report.push_loc(
            "model",
            key("doctor.check.credential"),
            level,
            (credential.describe_en(), credential.describe()),
        );
        if advice {
            report.advice_loc(tr_both(
                "doctor.advice.run_auth",
                &[("provider", &config.provider)],
            ));
        }

        // --- model catalog cache & role capabilities (offline) ------------
        {
            let settings = crate::agent::Settings::from_config(config);
            let now = crate::runtime::now_ms();
            for provider in crate::models::configured_providers(&settings) {
                let insp = crate::models::inspect_provider_offline(&settings, &provider, now);
                match insp.status {
                    crate::models::CacheStatus::Fresh => {
                        let cache = insp.cache.as_ref().unwrap();
                        let count = cache.models.len();
                        let updated = crate::runtime::format_utc(cache.fetched_at_ms);
                        report.push_loc(
                            "model",
                            key("doctor.check.model_catalog"),
                            Level::Ok,
                            tr_both(
                                "doctor.detail.catalog_fresh",
                                &[
                                    ("provider", &provider),
                                    ("count", &count),
                                    ("updated", &updated),
                                ],
                            ),
                        );
                    }
                    crate::models::CacheStatus::Stale => {
                        let cache = insp.cache.as_ref().unwrap();
                        let count = cache.models.len();
                        let updated = crate::runtime::format_utc(cache.fetched_at_ms);
                        report
                            .push_loc(
                                "model",
                                key("doctor.check.model_catalog"),
                                Level::Warn,
                                tr_both(
                                    "doctor.detail.catalog_stale",
                                    &[
                                        ("provider", &provider),
                                        ("count", &count),
                                        ("updated", &updated),
                                    ],
                                ),
                            )
                            .advice_loc(t_both("doctor.advice.models_refresh"));
                    }
                    crate::models::CacheStatus::ScopeMismatch => {
                        report
                            .push_loc(
                                "model",
                                key("doctor.check.model_catalog"),
                                Level::Warn,
                                tr_both(
                                    "doctor.detail.catalog_scope_mismatch",
                                    &[("provider", &provider)],
                                ),
                            )
                            .advice_loc(t_both("doctor.advice.models_refresh"));
                    }
                    crate::models::CacheStatus::Corrupted(ref reason) => {
                        report
                            .push_loc(
                                "model",
                                key("doctor.check.model_catalog"),
                                Level::Warn,
                                tr_both(
                                    "doctor.detail.catalog_corrupted",
                                    &[("provider", &provider), ("reason", reason)],
                                ),
                            )
                            .advice_loc(t_both("doctor.advice.models_refresh"));
                    }
                    crate::models::CacheStatus::Missing => {
                        report
                            .push_loc(
                                "model",
                                key("doctor.check.model_catalog"),
                                Level::Warn,
                                tr_both(
                                    "doctor.detail.catalog_missing",
                                    &[("provider", &provider)],
                                ),
                            )
                            .advice_loc(t_both("doctor.advice.models_refresh"));
                    }
                }
            }

            let awake_caps = crate::models::resolve_capabilities_offline(
                &settings,
                &config.provider,
                &config.model,
                true,
                now,
            );
            if awake_caps.availability == crate::models::ModelAvailability::Unavailable {
                report
                    .push_loc(
                        "model",
                        key("doctor.check.model_availability"),
                        Level::Warn,
                        tr_both(
                            "doctor.detail.model_unavailable",
                            &[("provider", &config.provider), ("model", &config.model)],
                        ),
                    )
                    .advice_loc(t_both("doctor.advice.models_list"));
            }
            // Every role's configured effort is compared with what its own model
            // advertises. A level that will not be sent is a warning with the exact
            // command that fixes it; missing metadata stays a manual override.
            for state in crate::modelctl::states(&settings) {
                let local = crate::modelctl::diagnose(&state);
                let english = crate::modelctl::diagnose_in(Lang::En, &state);
                let (Some(local), Some(english)) = (local, english) else {
                    continue;
                };
                if !local.warning {
                    continue;
                }
                let advice = (
                    english.fix.clone().unwrap_or_default(),
                    local.fix.clone().unwrap_or_default(),
                );
                let check = if state.role == crate::modelctl::Role::Awake {
                    key("doctor.check.reasoning_effort")
                } else {
                    key("doctor.check.role_reasoning_effort")
                };
                report
                    .push_loc(
                        "model",
                        check,
                        Level::Warn,
                        (english.message, local.message),
                    )
                    .advice_loc(advice);
            }
            for var in crate::modelctl::environment_overrides() {
                report.push_loc(
                    "model",
                    key("doctor.check.env_override"),
                    Level::Info,
                    (var.clone(), var),
                );
            }

            // Check distinct Dreaming / Compaction models so misconfigured secondary models surface too.
            let dream_choice = settings.dream_model();
            if dream_choice.provider != settings.provider || dream_choice.model != settings.model {
                let dream_caps = crate::models::resolve_capabilities_offline(
                    &settings,
                    &dream_choice.provider,
                    &dream_choice.model,
                    false,
                    now,
                );
                if dream_caps.window_source
                    == crate::context::ContextWindowSource::FallbackConservative
                {
                    report
                        .push_loc(
                            "model",
                            key("doctor.check.dream_model_window"),
                            Level::Warn,
                            tr_both(
                                "doctor.detail.role_model_fallback",
                                &[
                                    ("provider", &dream_choice.provider),
                                    ("model", &dream_choice.model),
                                    ("window", &dream_caps.context_window_tokens),
                                ],
                            ),
                        )
                        .advice_loc(t_both("doctor.advice.models_refresh"));
                }
            }
            let comp_choice = settings.compaction_model(crate::agent::Mode::Awake);
            if comp_choice.provider != settings.provider || comp_choice.model != settings.model {
                let comp_caps = crate::models::resolve_capabilities_offline(
                    &settings,
                    &comp_choice.provider,
                    &comp_choice.model,
                    false,
                    now,
                );
                if comp_caps.window_source
                    == crate::context::ContextWindowSource::FallbackConservative
                {
                    report
                        .push_loc(
                            "model",
                            key("doctor.check.compaction_model_window"),
                            Level::Warn,
                            tr_both(
                                "doctor.detail.role_model_fallback",
                                &[
                                    ("provider", &comp_choice.provider),
                                    ("model", &comp_choice.model),
                                    ("window", &comp_caps.context_window_tokens),
                                ],
                            ),
                        )
                        .advice_loc(t_both("doctor.advice.models_refresh"));
                }
            }
        }

        if network {
            let settings = crate::agent::Settings::from_config(config);
            let spinner = crate::ux::Spinner::start(ui, &t("doctor.spinner.asking_model"));
            let outcome = setup::verify_model(&settings).await;
            spinner.stop();
            match outcome {
                Ok(elapsed) => {
                    let secs = format!("{:.1}", elapsed.as_secs_f32());
                    report.push_loc(
                        "model",
                        key("doctor.check.live_request"),
                        Level::Ok,
                        tr_both("doctor.detail.answered", &[("secs", &secs)]),
                    );
                }
                Err(error) => {
                    let line = setup::one_line(&error);
                    report
                        .push_loc(
                            "model",
                            key("doctor.check.live_request"),
                            Level::Fail,
                            (line.clone(), line),
                        )
                        .advice_loc(t_both("doctor.advice.live_request"));
                }
            }
        } else {
            report.push_loc(
                "model",
                key("doctor.check.live_request"),
                Level::Info,
                t_both("doctor.detail.live_skipped"),
            );
        }

        // --- channel ------------------------------------------------------
        if auth::ilink_present() {
            report.push_loc(
                "channel",
                key("doctor.check.wechat_cred"),
                Level::Ok,
                t_both("doctor.detail.present"),
            );
            report.push_loc(
                "channel",
                key("doctor.check.owner_binding"),
                Level::Ok,
                t_both("doctor.detail.bound"),
            );
        } else {
            report
                .push_loc(
                    "channel",
                    key("doctor.check.wechat"),
                    Level::Warn,
                    t_both("doctor.detail.wechat_unconfigured"),
                )
                .advice_loc(t_both("doctor.advice.wechat_setup"));
        }

        // --- dreaming -----------------------------------------------------
        let cfg_settings = settings_of(config);
        report.push_loc(
            "dreaming",
            key("doctor.check.configuration"),
            Level::Info,
            (
                setup::dream_summary_in(Lang::En, &cfg_settings),
                setup::dream_summary(&cfg_settings),
            ),
        );
        let sched_detail = format!("{} ({})", config.dream.schedule, config.dream.timezone);
        report.push_loc(
            "dreaming",
            key("doctor.check.schedule"),
            Level::Info,
            (sched_detail.clone(), sched_detail),
        );
        if let Ok(daily) = crate::lifecycle::load(&config.home)
            && daily.is_rotation_pending()
        {
            let day = daily.pending_day.as_deref().unwrap_or("today");
            let phase = daily.rotation_phase.as_str();
            report.push_loc(
                "dreaming",
                key("doctor.check.rotation"),
                Level::Warn,
                tr_both(
                    "doctor.detail.rotation_pending",
                    &[("phase", &phase), ("day", &day)],
                ),
            );
        }
        if config.dream.enabled {
            let checkpoint = dream::load(&config.home).unwrap_or_default();
            if checkpoint.last_status == "running" {
                report.push_loc(
                    "dreaming",
                    key("doctor.check.last_run"),
                    Level::Warn,
                    t_both("doctor.detail.dream_incomplete"),
                );
            }
        }
        if let Ok(tasks) = crate::task::list_all(&config.home) {
            let blocked: Vec<_> = tasks
                .iter()
                .filter(|t| t.phase == crate::task::TaskPhase::Blocked)
                .collect();
            if !blocked.is_empty() {
                let first = blocked[0];
                let reason = first.blocked_reason.as_deref().unwrap_or("blocked");
                report
                    .push_loc(
                        "runtime",
                        key("doctor.check.tasks"),
                        Level::Warn,
                        tr_both(
                            "doctor.detail.task_blocked",
                            &[("session", &first.session_id), ("reason", &reason)],
                        ),
                    )
                    .advice_loc(t_both("doctor.advice.task_blocked"));
            }
        }
    }

    // --- service ----------------------------------------------------------
    let availability = service::availability();
    match &availability {
        Availability::Unsupported(reason) => {
            report
                .push_loc(
                    "service",
                    key("doctor.check.systemd"),
                    Level::Warn,
                    (
                        reason.clone(),
                        availability.localized().unwrap_or_else(|| reason.clone()),
                    ),
                )
                .advice_loc(t_both("doctor.advice.serve_foreground"));
        }
        Availability::Systemd => match service::status() {
            Ok(Some(status)) => {
                if status.is_active() {
                    report.push_loc(
                        "service",
                        key("doctor.check.unit"),
                        Level::Ok,
                        tr_both("doctor.detail.unit_active", &[("pid", &status.main_pid)]),
                    );
                } else if status.is_failed() {
                    let result_en = if status.result.is_empty() {
                        i18n::t_in(Lang::En, "doctor.detail.unknown_reason")
                    } else {
                        status.result.clone()
                    };
                    let result_loc = if status.result.is_empty() {
                        t("doctor.detail.unknown_reason")
                    } else {
                        status.result.clone()
                    };
                    report
                        .push_loc(
                            "service",
                            key("doctor.check.unit"),
                            Level::Fail,
                            (
                                i18n::tr_in(
                                    Lang::En,
                                    "doctor.detail.unit_failed",
                                    &[("result", &result_en), ("code", &status.exec_main_status)],
                                ),
                                tr(
                                    "doctor.detail.unit_failed",
                                    &[("result", &result_loc), ("code", &status.exec_main_status)],
                                ),
                            ),
                        )
                        .advice_loc(t_both("doctor.advice.unit_failed"));
                } else {
                    report
                        .push_loc(
                            "service",
                            key("doctor.check.unit"),
                            Level::Warn,
                            tr_both(
                                "doctor.detail.unit_inactive",
                                &[("state", &status.active_state)],
                            ),
                        )
                        .advice_loc(t_both("doctor.advice.unit_start"));
                }
                match service::is_enabled() {
                    Ok(true) => {
                        report.push_loc(
                            "service",
                            key("doctor.check.enabled_at_boot"),
                            Level::Ok,
                            t_both("common.yes"),
                        );
                    }
                    Ok(false) => {
                        report
                            .push_loc(
                                "service",
                                key("doctor.check.enabled_at_boot"),
                                Level::Warn,
                                t_both("common.no"),
                            )
                            .advice_loc(t_both("doctor.advice.service_enable"));
                    }
                    Err(error) => {
                        let line = setup::one_line(&error);
                        report.push_loc(
                            "service",
                            key("doctor.check.enabled_at_boot"),
                            Level::Warn,
                            (line.clone(), line),
                        );
                    }
                }
                if !service::is_root() {
                    match service::linger_enabled() {
                        Ok(Some(true)) => {
                            report.push_loc(
                                "service",
                                key("doctor.check.lingering"),
                                Level::Ok,
                                t_both("common.yes"),
                            );
                        }
                        Ok(Some(false)) => {
                            report
                                .push_loc(
                                    "service",
                                    key("doctor.check.lingering"),
                                    Level::Warn,
                                    t_both("doctor.detail.linger_off"),
                                )
                                .advice_loc(t_both("doctor.advice.linger_enable"));
                        }
                        Ok(None) => {
                            report.push_loc(
                                "service",
                                key("doctor.check.lingering"),
                                Level::Info,
                                t_both("doctor.detail.linger_unknown"),
                            );
                        }
                        Err(error) => {
                            let line = setup::one_line(&error);
                            report.push_loc(
                                "service",
                                key("doctor.check.lingering"),
                                Level::Info,
                                (line.clone(), line),
                            );
                        }
                    }
                }
            }
            Ok(None) => {
                report
                    .push_loc(
                        "service",
                        key("doctor.check.unit"),
                        Level::Warn,
                        t_both("doctor.detail.not_installed"),
                    )
                    .advice_loc(t_both("doctor.advice.service_install"));
            }
            Err(error) => {
                let line = setup::one_line(&error);
                report.push_loc(
                    "service",
                    key("doctor.check.unit"),
                    Level::Warn,
                    (line.clone(), line),
                );
            }
        },
    }

    // --- runtime ----------------------------------------------------------
    if let Ok(snapshot) = status::collect() {
        let channel_key = match snapshot.channel {
            ChannelView::Connected => i18n::key("doctor.detail.channel_connected"),
            ChannelView::Configured => i18n::key("doctor.detail.channel_configured"),
            ChannelView::LastKnown => i18n::key("doctor.detail.channel_last_known"),
            ChannelView::Expired => i18n::key("doctor.detail.channel_expired"),
            ChannelView::NotConfigured => i18n::key("doctor.detail.channel_not_configured"),
        };
        let level = match snapshot.channel {
            ChannelView::Connected => Level::Ok,
            ChannelView::NotConfigured => Level::Info,
            _ => Level::Warn,
        };
        report.push_loc(
            "runtime",
            key("doctor.check.channel"),
            level,
            t_both(channel_key),
        );
        let level = match snapshot.service {
            ServiceView::Running | ServiceView::Foreground => Level::Ok,
            ServiceView::Failed => Level::Fail,
            _ => Level::Warn,
        };
        let process = match snapshot.service {
            ServiceView::Unsupported => t_both("doctor.detail.process_unmanaged"),
            other => (
                other.localized_in(Lang::En).to_lowercase(),
                other.localized(),
            ),
        };
        report.push_loc("runtime", key("doctor.check.process"), level, process);
    }

    Ok(report)
}

fn settings_of(config: &crate::config::Config) -> crate::agent::Settings {
    crate::agent::Settings::from_config(config)
}

fn check_directory(report: &mut Report, section: &'static str, name_key: &str, path: &Path) {
    let p = path.display();
    if !path.exists() {
        report.push_loc(
            section,
            name_key,
            Level::Warn,
            tr_both("doctor.detail.dir_missing", &[("path", &p)]),
        );
        return;
    }
    if !path.is_dir() {
        report.push_loc(
            section,
            name_key,
            Level::Fail,
            tr_both("doctor.detail.dir_not_dir", &[("path", &p)]),
        );
        return;
    }
    let probe = path.join(format!(".nico-doctor.{}", std::process::id()));
    match std::fs::write(&probe, b"probe") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            report.push_loc(
                section,
                name_key,
                Level::Ok,
                tr_both("doctor.detail.dir_writable", &[("path", &p)]),
            );
        }
        Err(error) => {
            report.push_loc(
                section,
                name_key,
                Level::Fail,
                tr_both(
                    "doctor.detail.dir_not_writable",
                    &[("path", &p), ("error", &error)],
                ),
            );
        }
    }
}

#[cfg(unix)]
fn check_permissions(report: &mut Report, path: &Path, directory: bool) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    let mode = meta.permissions().mode() & 0o777;
    let expected = if directory { 0o700 } else { 0o600 };
    let name_key = if directory {
        i18n::key("doctor.check.dir_perms")
    } else {
        i18n::key("doctor.check.file_perms")
    };
    if mode & 0o077 != 0 {
        let mode_str = format!("{mode:o}");
        let p = path.display();
        report
            .push_loc(
                "credentials",
                name_key,
                Level::Warn,
                tr_both(
                    "doctor.detail.perms_open",
                    &[("mode", &mode_str), ("path", &p)],
                ),
            )
            .advice_loc(t_both("doctor.advice.perms_open"));
    } else {
        let mode_str = format!("{mode:o}");
        report.push_loc(
            "credentials",
            name_key,
            Level::Ok,
            (mode_str.clone(), mode_str),
        );
    }
    let _ = expected;
}

#[cfg(not(unix))]
fn check_permissions(_report: &mut Report, _path: &Path, _directory: bool) {}

fn section_title(section: &str) -> String {
    match section {
        "host" => t("doctor.section.host"),
        "binary" => t("doctor.section.binary"),
        "config" => t("doctor.section.config"),
        "state" => t("doctor.section.state"),
        "workspace" => t("doctor.section.workspace"),
        "skills" => t("doctor.section.skills"),
        "credentials" => t("doctor.section.credentials"),
        "model" => t("doctor.section.model"),
        "channel" => t("doctor.section.channel"),
        "dreaming" => t("doctor.section.dreaming"),
        "service" => t("doctor.section.service"),
        "runtime" => t("doctor.section.runtime"),
        other => other.to_uppercase(),
    }
}

/// Renders the report.
pub fn render(ui: &Ui, report: &Report) -> Vec<String> {
    let mut lines = vec![
        String::new(),
        format!("  {}", ui.title(&t("doctor.title"))),
        String::new(),
    ];
    let col = report
        .checks
        .iter()
        .map(|check| crate::ux::display_width(check.display_name.as_deref().unwrap_or(&check.name)))
        .max()
        .unwrap_or(18)
        .max(18);
    let mut section = "";
    for check in &report.checks {
        if check.section != section {
            section = check.section;
            if !lines.last().is_some_and(|line: &String| line.is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!(
                "  {}",
                ui.dim(&section_title(section).to_uppercase())
            ));
        }
        let (symbol, accent) = match check.level {
            Level::Ok => (ui.symbol("check"), Accent::Green),
            Level::Warn => (ui.symbol("warn"), Accent::Yellow),
            Level::Fail => (ui.symbol("cross"), Accent::Red),
            Level::Info => (ui.symbol("bullet"), Accent::Dim),
        };
        let name = check.display_name.as_deref().unwrap_or(&check.name);
        let detail = check.display_detail.as_deref().unwrap_or(&check.detail);
        lines.push(format!(
            "   {} {}  {}",
            ui.accent(accent, symbol),
            ui.dim(&crate::ux::pad_right(name, col)),
            detail
        ));
        if let Some(advice) = check.display_advice.as_deref().or(check.advice.as_deref()) {
            lines.push(format!(
                "      {} {}",
                ui.arrow(),
                ui.accent(accent, advice)
            ));
        }
    }
    lines.push(String::new());
    let summary = if report.failures() > 0 {
        let problems = tn("doctor.plural.problems", report.failures() as u64, &[]);
        let warnings = tn("doctor.plural.warnings", report.warnings() as u64, &[]);
        tr(
            "doctor.summary.problems_and_warnings",
            &[("problems", &problems), ("warnings", &warnings)],
        )
    } else if report.warnings() > 0 {
        let warnings = tn("doctor.plural.warnings", report.warnings() as u64, &[]);
        tr("doctor.summary.warnings_only", &[("warnings", &warnings)])
    } else {
        t("doctor.summary.ok")
    };
    let accent = if report.failures() > 0 {
        Accent::Red
    } else if report.warnings() > 0 {
        Accent::Yellow
    } else {
        Accent::Green
    };
    lines.push(format!("  {}", ui.accent(accent, &summary)));
    lines.push(String::new());
    lines
}

/// Exit code: 0 healthy, 1 problems found, 2 unusable configuration.
pub fn exit_code(report: &Report) -> i32 {
    if report
        .checks
        .iter()
        .any(|check| check.section == "config" && check.level == Level::Fail)
    {
        2
    } else if report.failures() > 0 {
        1
    } else {
        0
    }
}

/// Machine-readable form.
pub fn render_json(report: &Report) -> serde_json::Value {
    let checks: Vec<serde_json::Value> = report
        .checks
        .iter()
        .map(|check| {
            serde_json::json!({
                "section": check.section,
                "check": check.name,
                "level": match check.level {
                    Level::Ok => "ok",
                    Level::Warn => "warn",
                    Level::Fail => "fail",
                    Level::Info => "info",
                },
                "detail": check.detail,
                "advice": check.advice,
            })
        })
        .collect();
    serde_json::json!({
        "ok": report.failures() == 0,
        "failures": report.failures(),
        "warnings": report.warnings(),
        "checks": checks,
    })
}

/// Reports the effective configuration file, used by `nico config path`.
pub fn config_path_line() -> Result<String> {
    let path = crate::paths::config_file()?;
    let _ = configure::find("provider");
    Ok(path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_distinguish_broken_config_from_warnings() {
        let mut report = Report::new();
        report.push("host", "Platform", Level::Warn, "x");
        assert_eq!(exit_code(&report), 0);
        let mut report = Report::new();
        report.push("config", "File", Level::Fail, "invalid");
        assert_eq!(exit_code(&report), 2);
        let mut report = Report::new();
        report.push("model", "Key", Level::Fail, "missing");
        assert_eq!(exit_code(&report), 1);
    }

    #[test]
    fn advice_attaches_to_the_last_check() {
        let mut report = Report::new();
        report.push("service", "Unit", Level::Warn, "not installed");
        let report = report.advice("Run `nico service install`");
        assert_eq!(
            report.checks[0].advice.as_deref(),
            Some("Run `nico service install`")
        );
    }

    #[test]
    fn rendering_keeps_advice_next_to_its_check() {
        let ui = Ui::plain();
        let mut report = Report::new();
        report.push("config", "File", Level::Warn, "missing");
        let report = report.advice("Run `nico setup`");
        let lines = render(&ui, report);
        let text = lines.join("\n");
        assert!(text.contains("CONFIG"));
        assert!(text.contains("Run `nico setup`"));
        assert!(text.contains("1 warning"));
    }
}
