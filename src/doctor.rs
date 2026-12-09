//! `nico doctor`: a non-destructive check of the installation.
//!
//! The point is to answer "where is it broken?" without changing anything. Every
//! check reports one of four levels and, when something is wrong, the exact
//! command that is likely to fix it. Nothing is repaired automatically and
//! nothing touches the network unless `--network` is passed (which costs a
//! little model quota, so it is never the default).

use crate::{
    auth::{self, ModelCredential},
    configure, dream, paths,
    service::{self, Availability},
    setup,
    status::{self, ChannelView, ServiceView},
    ux::{Accent, Ui},
};
use anyhow::Result;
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
}

pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    fn new() -> Self {
        Self { checks: Vec::new() }
    }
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
        });
        self
    }
    fn advice(&mut self, advice: impl Into<String>) -> &mut Self {
        if let Some(last) = self.checks.last_mut() {
            last.advice = Some(advice.into());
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
    report.push(
        "host",
        "Platform",
        Level::Info,
        format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
    );
    if cfg!(target_env = "musl") {
        report.push(
            "host",
            "libc",
            Level::Ok,
            "static (musl): no runtime dependency",
        );
    } else if cfg!(unix) {
        report.push(
            "host",
            "libc",
            Level::Info,
            "dynamic; the release build is static for Linux",
        );
    }

    if service::is_root() {
        report
            .push(
                "host",
                "Account",
                Level::Warn,
                "running as root: Nico's bash tool executes commands with root privileges",
            )
            .advice("Use a dedicated non-root account if you want OS-level privilege isolation");
    }

    // --- binary -----------------------------------------------------------
    let binary = std::env::current_exe().ok();
    match &binary {
        Some(path) => {
            report.push("binary", "Path", Level::Info, path.display().to_string());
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
                report.push("binary", "In PATH", Level::Ok, "yes");
            } else {
                report
                    .push(
                        "binary",
                        "In PATH",
                        Level::Warn,
                        format!(
                            "{} is not on PATH",
                            path.parent().unwrap_or(Path::new(".")).display()
                        ),
                    )
                    .advice(format!(
                        "Run `export PATH=\"{}:$PATH\"` (add it to your shell profile to keep it), or use {}",
                        path.parent().unwrap_or(Path::new(".")).display(),
                        path.display()
                    ));
            }
        }
        None => {
            report.push(
                "binary",
                "Path",
                Level::Fail,
                "cannot determine the binary path",
            );
        }
    }
    report.push(
        "binary",
        "Version",
        Level::Info,
        format!("v{}", env!("CARGO_PKG_VERSION")),
    );

    // --- configuration ----------------------------------------------------
    match &config {
        Ok(config) => {
            if config.path.exists() {
                report.push(
                    "config",
                    "File",
                    Level::Ok,
                    config.path.display().to_string(),
                );
            } else {
                report
                    .push(
                        "config",
                        "File",
                        Level::Warn,
                        format!("{} does not exist", config.path.display()),
                    )
                    .advice("Run `nico setup`");
            }
            report.push(
                "config",
                "Provider",
                Level::Info,
                format!("{} / {}", config.provider, config.model),
            );
            if !config.allow_write {
                report
                    .push(
                        "config",
                        "Permissions",
                        Level::Fail,
                        "legacy allow_write = false blocks startup in v0.4.0 (bash runs with OS-account privileges)",
                    )
                    .advice(
                        "Confirm the v0.4.0 OS-account model with `nico config set allow_write true` (or remove allow_write), or stay on v0.3.1",
                    );
            }
        }
        Err(error) => {
            report
                .push("config", "File", Level::Fail, setup::one_line(error))
                .advice("Fix the file with `nico config edit`");
        }
    }

    if let Ok(config) = &config {
        // --- directories --------------------------------------------------
        check_directory(&mut report, "state", "State directory", &config.home);
        check_directory(&mut report, "workspace", "Workspace", &config.workspace);
        match auth::directory() {
            Ok(dir) => {
                check_directory(&mut report, "credentials", "Credential directory", &dir);
                check_permissions(&mut report, &dir, true);
            }
            Err(error) => {
                report.push(
                    "credentials",
                    "Directory",
                    Level::Fail,
                    setup::one_line(&error),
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
            report.push("workspace", "Core documents", Level::Ok, "all five present");
        } else {
            report
                .push(
                    "workspace",
                    "Core documents",
                    Level::Warn,
                    format!("missing: {}", missing.join(", ")),
                )
                .advice("Run `nico workspace init` (it never overwrites an existing document)");
        }
        let legacy_docs = crate::workspace::legacy_tool_references(&config.workspace);
        if !legacy_docs.is_empty() {
            let verb = if legacy_docs.len() == 1 {
                "mentions"
            } else {
                "mention"
            };
            report
                .push(
                    "workspace",
                    "Tool guidance",
                    Level::Warn,
                    format!(
                        "{} still {verb} removed v0.3 document tools (runtime prompt overrides them with bash/read/write/edit)",
                        legacy_docs.join(", ")
                    ),
                )
                .advice(
                    "Optional: review those user-owned docs at your convenience; Nico never overwrites them",
                );
        }
        if config.sessions.is_dir() {
            let records = crate::session::list(&config.sessions).unwrap_or_default();
            let bytes: u64 = records.iter().map(|entry| entry.bytes).sum();
            report.push(
                "workspace",
                "Sessions",
                Level::Info,
                format!("{} record(s), {}", records.len(), status::bytes(bytes)),
            );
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
        report.push("model", "Credential", level, credential.describe());
        if advice {
            report.advice(format!("Run `nico auth {}`", config.provider));
        }
        if network {
            let settings = crate::agent::Settings::from_config(config);
            let spinner = crate::ux::Spinner::start(ui, "asking the model");
            let outcome = setup::verify_model(&settings).await;
            spinner.stop();
            match outcome {
                Ok(elapsed) => {
                    report.push(
                        "model",
                        "Live request",
                        Level::Ok,
                        format!("answered in {:.1} s", elapsed.as_secs_f32()),
                    );
                }
                Err(error) => {
                    report
                        .push(
                            "model",
                            "Live request",
                            Level::Fail,
                            setup::one_line(&error),
                        )
                        .advice("Check the key and the model name, then retry `nico auth`");
                }
            }
        } else {
            report.push(
                "model",
                "Live request",
                Level::Info,
                "skipped (pass --network to send one small request)",
            );
        }

        // --- channel ------------------------------------------------------
        if auth::ilink_present() {
            report.push("channel", "WeChat credential", Level::Ok, "present");
            report.push("channel", "Owner binding", Level::Ok, "bound");
        } else {
            report
                .push(
                    "channel",
                    "WeChat",
                    Level::Warn,
                    "not configured (terminal only)",
                )
                .advice("Run `nico setup` and choose WeChat if you want a channel");
        }

        // --- dreaming -----------------------------------------------------
        report.push(
            "dreaming",
            "Configuration",
            Level::Info,
            setup::dream_summary(&settings_of(config)),
        );
        if config.dream.enabled {
            let checkpoint = dream::load(&config.home).unwrap_or_default();
            if checkpoint.last_status == "running" {
                report.push(
                    "dreaming",
                    "Last run",
                    Level::Warn,
                    "a previous run did not finish; the next run re-processes that experience",
                );
            }
        }
    }

    // --- service ----------------------------------------------------------
    match service::availability() {
        Availability::Unsupported(reason) => {
            report
                .push("service", "systemd", Level::Warn, reason)
                .advice("Run `nico serve` in the foreground, or use your own supervisor");
        }
        Availability::Systemd => match service::status() {
            Ok(Some(status)) => {
                if status.is_active() {
                    report.push(
                        "service",
                        "Unit",
                        Level::Ok,
                        format!("active (running), pid {}", status.main_pid),
                    );
                } else if status.is_failed() {
                    report
                        .push(
                            "service",
                            "Unit",
                            Level::Fail,
                            format!(
                                "failed ({}), exit status {}",
                                if status.result.is_empty() {
                                    "unknown reason"
                                } else {
                                    &status.result
                                },
                                status.exec_main_status
                            ),
                        )
                        .advice("Run `nico logs --lines 50` to see why it exited");
                } else {
                    report
                        .push(
                            "service",
                            "Unit",
                            Level::Warn,
                            format!("installed but {}", status.active_state),
                        )
                        .advice("Start it with `nico start`");
                }
                match service::is_enabled() {
                    Ok(true) => {
                        report.push("service", "Enabled at boot", Level::Ok, "yes");
                    }
                    Ok(false) => {
                        report
                            .push("service", "Enabled at boot", Level::Warn, "no")
                            .advice("Run `nico service enable`");
                    }
                    Err(error) => {
                        report.push(
                            "service",
                            "Enabled at boot",
                            Level::Warn,
                            setup::one_line(&error),
                        );
                    }
                }
                if !service::is_root() {
                    match service::linger_enabled() {
                        Ok(Some(true)) => {
                            report.push("service", "Lingering", Level::Ok, "yes");
                        }
                        Ok(Some(false)) => {
                            report
                                .push(
                                    "service",
                                    "Lingering",
                                    Level::Warn,
                                    "off: the service stops when the last session ends",
                                )
                                .advice("Run `loginctl enable-linger $USER`");
                        }
                        Ok(None) => {
                            report.push(
                                "service",
                                "Lingering",
                                Level::Info,
                                "unknown (loginctl unavailable)",
                            );
                        }
                        Err(error) => {
                            report.push(
                                "service",
                                "Lingering",
                                Level::Info,
                                setup::one_line(&error),
                            );
                        }
                    }
                }
            }
            Ok(None) => {
                report
                    .push("service", "Unit", Level::Warn, "not installed")
                    .advice("Run `nico service install`");
            }
            Err(error) => {
                report.push("service", "Unit", Level::Warn, setup::one_line(&error));
            }
        },
    }

    // --- runtime ----------------------------------------------------------
    if let Ok(snapshot) = status::collect() {
        let channel = match snapshot.channel {
            ChannelView::Connected => "connected",
            ChannelView::Configured => "configured, no live connection",
            ChannelView::LastKnown => "last known (stale heartbeat)",
            ChannelView::Expired => "authorization expired",
            ChannelView::NotConfigured => "not configured",
        };
        let level = match snapshot.channel {
            ChannelView::Connected => Level::Ok,
            ChannelView::NotConfigured => Level::Info,
            _ => Level::Warn,
        };
        report.push("runtime", "Channel", level, channel);
        let level = match snapshot.service {
            ServiceView::Running | ServiceView::Foreground => Level::Ok,
            ServiceView::Failed => Level::Fail,
            _ => Level::Warn,
        };
        let process = match snapshot.service {
            ServiceView::Unsupported => "unmanaged (no service manager)".to_owned(),
            other => other.label().to_lowercase(),
        };
        report.push("runtime", "Process", level, process);
    }

    Ok(report)
}

fn settings_of(config: &crate::config::Config) -> crate::agent::Settings {
    crate::agent::Settings::from_config(config)
}

fn check_directory(report: &mut Report, section: &'static str, label: &str, path: &Path) {
    if !path.exists() {
        report.push(
            section,
            label,
            Level::Warn,
            format!("{} does not exist", path.display()),
        );
        return;
    }
    if !path.is_dir() {
        report.push(
            section,
            label,
            Level::Fail,
            format!("{} is not a directory", path.display()),
        );
        return;
    }
    let probe = path.join(format!(".nico-doctor.{}", std::process::id()));
    match std::fs::write(&probe, b"probe") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            report.push(
                section,
                label,
                Level::Ok,
                format!("{} (writable)", path.display()),
            );
        }
        Err(error) => {
            report.push(
                section,
                label,
                Level::Fail,
                format!("{} is not writable: {error}", path.display()),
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
    let label = if directory {
        "Directory permissions"
    } else {
        "File permissions"
    };
    if mode & 0o077 != 0 {
        report
            .push(
                "credentials",
                label,
                Level::Warn,
                format!("{mode:o} on {} (group/other can read)", path.display()),
            )
            .advice("chmod it to 700 (directories) or 600 (files)");
    } else {
        report.push("credentials", label, Level::Ok, format!("{mode:o}"));
    }
    let _ = expected;
}

#[cfg(not(unix))]
fn check_permissions(_report: &mut Report, _path: &Path, _directory: bool) {}

/// Renders the report.
pub fn render(ui: &Ui, report: &Report) -> Vec<String> {
    let mut lines = vec![
        String::new(),
        format!("  {}", ui.title("Nico doctor")),
        String::new(),
    ];
    let mut section = "";
    for check in &report.checks {
        if check.section != section {
            section = check.section;
            if !lines.last().is_some_and(|line: &String| line.is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("  {}", ui.dim(&section.to_uppercase())));
        }
        let (symbol, accent) = match check.level {
            Level::Ok => (ui.symbol("check"), Accent::Green),
            Level::Warn => (ui.symbol("warn"), Accent::Yellow),
            Level::Fail => (ui.symbol("cross"), Accent::Red),
            Level::Info => (ui.symbol("bullet"), Accent::Dim),
        };
        lines.push(format!(
            "   {} {}  {}",
            ui.accent(accent, symbol),
            ui.dim(&format!("{:<18}", check.name)),
            check.detail
        ));
        if let Some(advice) = &check.advice {
            lines.push(format!(
                "      {} {}",
                ui.arrow(),
                ui.accent(accent, advice)
            ));
        }
    }
    lines.push(String::new());
    let summary = if report.failures() > 0 {
        format!(
            "{} problem(s) and {} warning(s) found.",
            report.failures(),
            report.warnings()
        )
    } else if report.warnings() > 0 {
        format!("No problems, {} warning(s).", report.warnings())
    } else {
        "Everything checks out.".to_owned()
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
    let path = paths::config_file()?;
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
