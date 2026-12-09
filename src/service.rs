//! Background service lifecycle: one systemd unit, in the system or user scope.
//!
//! Nico does not implement a daemon manager. On Linux it installs one unit,
//! lets systemd own start/stop/restart and reads state back from `systemctl`.
//! Root deployments use `/etc/systemd/system/nico.service`; other users use an
//! XDG user unit. Both run the same `nico serve` against the same HOME and
//! configuration, so the documents, credentials and memory are one instance.
//!
//! Logs go to journald: the receiver writes plain lines, no art and no
//! animation, because a service log is not a terminal.

use crate::{
    config::Config,
    i18n::{t, tn, tr},
    paths,
};
use anyhow::{Context, Result, bail};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

pub const UNIT: &str = "nico.service";
/// Written into the unit so lifecycle commands never remove a file the operator
/// wrote by hand.
pub const UNIT_MARKER: &str = "# Managed by Nico Agents";
/// Exit code used when another receiver already holds the single-instance lock.
/// The generated unit lists it in `RestartPreventExitStatus=`, so a duplicate
/// start does not turn into a restart loop.
pub const ALREADY_RUNNING_EXIT: i32 = 17;

/// Where the service should find the program and its configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installation {
    pub binary: PathBuf,
    pub config: PathBuf,
    pub home: PathBuf,
    /// Path and non-secret instance variables inherited from the installing
    /// shell. Credentials are never included; they belong in the credential
    /// store.
    pub environment: Vec<(String, String)>,
}

impl Installation {
    /// Captures everything the service needs from the current process.
    pub fn detect(binary: PathBuf) -> Result<Self> {
        let config = paths::config_file()?;
        let home = paths::home()?;
        if !home.is_absolute() {
            bail!(
                "{}",
                tr("service.err.home_relative", &[("path", &home.display())])
            );
        }
        if !config.is_absolute() {
            bail!(
                "{}",
                tr(
                    "service.err.config_relative",
                    &[("path", &config.display())]
                )
            );
        }
        check_config_paths(&config)?;
        Ok(Self {
            binary,
            config,
            home,
            environment: paths::service_environment()?,
        })
    }
}

fn check_config_paths(path: &Path) -> Result<()> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let config = Config::parse_text(path, &text)?;
    for (label, value) in [
        ("home", &config.home),
        ("workspace", &config.workspace),
        ("sessions", &config.sessions),
    ] {
        if !value.is_absolute() {
            bail!(
                "{}",
                tr(
                    "service.err.relative_config_path",
                    &[
                        ("label", &label),
                        ("value", &value.display()),
                        ("path", &path.display()),
                    ]
                )
            );
        }
    }
    Ok(())
}

/// The systemd manager a command talks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    System,
    User,
}

impl Scope {
    fn flag(self) -> Option<&'static str> {
        match self {
            Self::System => None,
            Self::User => Some("--user"),
        }
    }
}

/// Whether this host can run a background service at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    Systemd,
    Unsupported(String),
}

impl Availability {
    pub fn is_supported(&self) -> bool {
        matches!(self, Self::Systemd)
    }
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Systemd => None,
            Self::Unsupported(reason) => Some(reason),
        }
    }
    pub fn localized(&self) -> Option<String> {
        let reason = self.reason()?;
        let key = match reason {
            "this platform has no systemd services" => {
                Some(crate::i18n::key("service.unavailable.no_systemd"))
            }
            "systemctl was not found; use your own supervisor if you want a service" => {
                Some(crate::i18n::key("service.unavailable.no_systemctl"))
            }
            "no systemd manager is reachable (is systemd running?)" => {
                Some(crate::i18n::key("service.unavailable.unreachable"))
            }
            _ => None,
        };
        Some(key.map(t).unwrap_or_else(|| reason.to_owned()))
    }
}

/// True for UID 0. Read from `/proc` so a missing `id` does not change the
/// answer.
pub fn is_root() -> bool {
    cfg!(target_os = "linux")
        && std::fs::read_to_string("/proc/self/status").is_ok_and(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("Uid:"))
                .and_then(|ids| ids.split_whitespace().nth(1))
                == Some("0")
        })
}

fn system_unit_path() -> PathBuf {
    PathBuf::from("/etc/systemd/system").join(UNIT)
}

fn user_unit_path() -> Result<PathBuf> {
    Ok(paths::config_home()?.join("systemd/user").join(UNIT))
}

/// The unit this installation currently uses, and the legacy user unit that may
/// still hold an older deployment.
#[derive(Clone, Debug)]
struct Host {
    scope: Scope,
    unit: PathBuf,
    /// Root only: the user unit a previous version installed. Kept addressable
    /// until a successful migration removes it.
    legacy: Option<PathBuf>,
}

fn user_manager_reachable() -> bool {
    Process
        .run(Scope::User, &["show-environment"])
        .is_ok_and(|output| output.status.success())
}

fn host() -> Result<Host> {
    if !is_root() {
        return Ok(Host {
            scope: Scope::User,
            unit: user_unit_path()?,
            legacy: None,
        });
    }
    let legacy = user_unit_path()?;
    let system = system_unit_path();
    let scope = if system.exists() {
        Scope::System
    } else if unit_is_ours(&legacy) && user_manager_reachable() {
        // A live legacy root deployment keeps using the user manager until its
        // migration succeeds. An unreachable manager means it cannot be running,
        // so commands address the system scope instead of failing generically.
        Scope::User
    } else {
        Scope::System
    };
    Ok(Host {
        scope,
        unit: if scope == Scope::System {
            system
        } else {
            legacy.clone()
        },
        legacy: Some(legacy),
    })
}

fn current_scope() -> Scope {
    host().map(|host| host.scope).unwrap_or(if is_root() {
        Scope::System
    } else {
        Scope::User
    })
}

fn current_unit_path() -> Result<PathBuf> {
    if is_root() {
        Ok(system_unit_path())
    } else {
        user_unit_path()
    }
}

/// Runs systemctl through a trait so failure handling can be tested without a
/// real service manager.
trait Backend {
    fn run(&self, scope: Scope, args: &[&str]) -> Result<Output>;
}

struct Process;

impl Backend for Process {
    fn run(&self, scope: Scope, args: &[&str]) -> Result<Output> {
        let mut command = Command::new("systemctl");
        if let Some(flag) = scope.flag() {
            command.arg(flag);
        }
        command
            .arg("--no-pager")
            .args(args)
            .output()
            .with_context(|| {
                format!(
                    "cannot run `systemctl {}{}`",
                    scope
                        .flag()
                        .map(|flag| format!("{flag} "))
                        .unwrap_or_default(),
                    args.join(" ")
                )
            })
    }
}

fn succeeded(backend: &dyn Backend, scope: Scope, args: &[&str]) -> Result<bool> {
    Ok(backend.run(scope, args)?.status.success())
}

fn output_text(backend: &dyn Backend, scope: Scope, args: &[&str]) -> Result<String> {
    let output = backend.run(scope, args)?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        bail!(
            "`systemctl {}{}` failed: {}",
            scope
                .flag()
                .map(|flag| format!("{flag} "))
                .unwrap_or_default(),
            args.join(" "),
            if message.is_empty() {
                "no output".to_owned()
            } else {
                message
            }
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Detects a usable systemd manager for the current scope.
pub fn availability() -> Availability {
    if !cfg!(target_os = "linux") {
        return Availability::Unsupported("this platform has no systemd services".to_owned());
    }
    if Command::new("systemctl").arg("--version").output().is_err() {
        return Availability::Unsupported(
            "systemctl was not found; use your own supervisor if you want a service".to_owned(),
        );
    }
    match Process.run(current_scope(), &["show-environment"]) {
        Ok(output) if output.status.success() => Availability::Systemd,
        Ok(_) => Availability::Unsupported(
            "no systemd manager is reachable (is systemd running?)".to_owned(),
        ),
        Err(error) => Availability::Unsupported(error.to_string()),
    }
}

/// The unit path this installation uses.
pub fn unit_path() -> Result<PathBuf> {
    current_unit_path()
}

/// Quotes one argument for an `ExecStart=` line. `%` starts a specifier, `\`
/// and `"` are escapes, so all three are doubled.
pub fn quote_argument(value: &str) -> String {
    let quoted = value
        .replace('%', "%%")
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("\"{quoted}\"")
}

/// Never written to a unit, even if a caller passes it in.
fn is_sensitive(name: &str) -> bool {
    name.eq_ignore_ascii_case("DEEPSEEK_API_KEY") || name.starts_with("NICO_TOKEN")
}

/// The unit file contents for this installation.
pub fn unit_contents(installation: &Installation) -> String {
    unit_contents_in(installation, current_scope())
}

fn unit_contents_in(installation: &Installation, scope: Scope) -> String {
    let mut environment: Vec<(String, String)> = vec![
        (
            "HOME".to_owned(),
            installation.home.to_string_lossy().into_owned(),
        ),
        (
            "NICO_CONFIG".to_owned(),
            installation.config.to_string_lossy().into_owned(),
        ),
    ];
    for (name, value) in &installation.environment {
        if is_sensitive(name) || environment.iter().any(|(seen, _)| seen == name) {
            continue;
        }
        environment.push((name.clone(), value.clone()));
    }
    let environment = environment
        .iter()
        .map(|(name, value)| format!("Environment={name}={}\n", quote_argument(value)))
        .collect::<String>();
    let target = match scope {
        Scope::System => "multi-user.target",
        Scope::User => "default.target",
    };
    format!(
        "{UNIT_MARKER} — do not edit; `nico service install` recreates this file.\n\
         [Unit]\n\
         Description=Nico Agents — Personal AI Companion\n\
         Documentation=https://github.com/kenwaytis/nico-agents#readme\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={} serve\n\
         WorkingDirectory={}\n\
         {environment}Restart=on-failure\n\
         RestartSec=5\n\
         RestartPreventExitStatus={ALREADY_RUNNING_EXIT}\n\
         TimeoutStopSec=20\n\
         KillSignal=SIGTERM\n\
         NoNewPrivileges=true\n\
         PrivateTmp=true\n\
         \n\
         [Install]\n\
         WantedBy={target}\n",
        quote_argument(&installation.binary.to_string_lossy()),
        installation.home.to_string_lossy().replace('%', "%%"),
    )
}

/// Writes the unit for this installation and, when it is a migration, moves the
/// running deployment with it. See [`install`].
///
/// This lower-level function writes one file and performs no service action; it
/// exists for tests and for tools that already manage the lifecycle themselves.
pub fn install_unit(installation: &Installation) -> Result<PathBuf> {
    let path = current_unit_path()?;
    if path.exists() && !unit_is_ours(&path) {
        bail!(
            "{}",
            tr("service.err.not_ours", &[("path", &path.display())])
        );
    }
    write_unit(&path, &unit_contents(installation))?;
    Ok(path)
}

fn write_unit(path: &Path, contents: &str) -> Result<()> {
    paths::write_atomic(path, contents.as_bytes(), false)
}

/// How to treat an already installed deployment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartMode {
    /// Install only, but keep a running legacy service running (on the new
    /// unit).
    No,
    /// Start the unit and wait until it is healthy.
    Start,
    /// Restart it, so a changed configuration takes effect.
    Restart,
}

/// Installs the unit and, for a legacy root deployment, migrates it.
///
/// The sequence is transactional at the level of the service files and systemd
/// state, not user data: the previous unit content, its enabled state and its
/// active state are recorded before anything is stopped. A failure restores
/// them; a rollback that cannot complete reports the state it left behind and
/// the exact commands that finish the job by hand.
pub fn install(installation: &Installation, mode: StartMode) -> Result<PathBuf> {
    // Installation always targets the canonical scope: system for root, user for
    // everyone else. A legacy root user unit is migrated by `install_with`, even
    // though ordinary commands still address it until that migration succeeds.
    let host = if is_root() {
        Host {
            scope: Scope::System,
            unit: system_unit_path(),
            legacy: Some(user_unit_path()?),
        }
    } else {
        Host {
            scope: Scope::User,
            unit: user_unit_path()?,
            legacy: None,
        }
    };
    install_with(&Process, &host, installation, mode, HEALTH_WINDOW, true)
}

/// The state of a legacy user unit, recorded before it is touched.
#[derive(Debug)]
struct Legacy {
    path: PathBuf,
    contents: Vec<u8>,
    active: bool,
    enabled: bool,
}

fn install_with(
    backend: &dyn Backend,
    host: &Host,
    installation: &Installation,
    mode: StartMode,
    window: Duration,
    allow_migration: bool,
) -> Result<PathBuf> {
    let path = host.unit.clone();
    if path.exists() && !unit_is_ours(&path) {
        bail!(
            "{}",
            tr("service.err.not_ours", &[("path", &path.display())])
        );
    }
    let previous = path.exists().then(|| std::fs::read(&path)).transpose()?;
    let previous_active =
        previous.is_some() && succeeded(backend, host.scope, &["is-active", "--quiet", UNIT])?;
    let previous_enabled =
        previous.is_some() && succeeded(backend, host.scope, &["is-enabled", "--quiet", UNIT])?;
    let legacy = if allow_migration {
        match &host.legacy {
            Some(legacy) if legacy.exists() => Some(record_legacy(backend, legacy)?),
            _ => None,
        }
    } else {
        None
    };
    // Preflight before any service state changes: the new unit must be
    // writable, and the migration must be reversible.
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| tr("common.err.cannot_create", &[("path", &dir.display())]))?;
    }
    let mut legacy_stopped = false;
    let mut new_enabled = false;
    let mut new_started = false;
    let mut legacy_removed = false;
    let result = (|| -> Result<()> {
        write_unit(&path, &unit_contents_in(installation, host.scope))?;
        output_text(backend, host.scope, &["daemon-reload"])?;
        if let Some(legacy) = &legacy {
            if !succeeded(backend, Scope::User, &["stop", UNIT])? {
                bail!("`systemctl --user stop {UNIT}` failed");
            }
            legacy_stopped = true;
            if succeeded(backend, Scope::User, &["is-active", "--quiet", UNIT])? {
                bail!("the legacy user service is still running after `stop`");
            }
            if !succeeded(backend, Scope::User, &["disable", UNIT])? {
                bail!("`systemctl --user disable {UNIT}` failed");
            }
            std::fs::remove_file(&legacy.path)
                .with_context(|| format!("cannot remove {}", legacy.path.display()))?;
            legacy_removed = true;
            let _ = backend.run(Scope::User, &["daemon-reload"]);
        }
        output_text(backend, host.scope, &["enable", UNIT])?;
        new_enabled = true;
        let start = match mode {
            StartMode::Start => true,
            StartMode::Restart => {
                new_started = true;
                restart_in(backend, host.scope, window)?;
                false
            }
            StartMode::No => legacy.as_ref().is_some_and(|legacy| legacy.active),
        };
        if start {
            new_started = true;
            start_in(backend, host.scope, window)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback(
            backend,
            host,
            previous.as_deref(),
            previous_active,
            previous_enabled,
            legacy.as_ref(),
            legacy_stopped,
            new_enabled,
            new_started,
            legacy_removed,
            error,
        ));
    }
    Ok(path)
}

fn record_legacy(backend: &dyn Backend, path: &Path) -> Result<Legacy> {
    if !unit_is_ours(path) {
        bail!(
            "{}",
            tr("service.err.not_ours", &[("path", &path.display())])
        );
    }
    let reachable = backend.run(Scope::User, &["show-environment"])?;
    if !reachable.status.success() {
        bail!("{}", t("service.err.root_user_manager_unreachable"));
    }
    Ok(Legacy {
        path: path.to_path_buf(),
        contents: std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?,
        active: succeeded(backend, Scope::User, &["is-active", "--quiet", UNIT])?,
        enabled: succeeded(backend, Scope::User, &["is-enabled", "--quiet", UNIT])?,
    })
}

#[allow(clippy::too_many_arguments)]
fn rollback(
    backend: &dyn Backend,
    host: &Host,
    previous: Option<&[u8]>,
    previous_active: bool,
    previous_enabled: bool,
    legacy: Option<&Legacy>,
    legacy_stopped: bool,
    new_enabled: bool,
    new_started: bool,
    legacy_removed: bool,
    error: anyhow::Error,
) -> anyhow::Error {
    let mut notes = Vec::new();
    let mut complete = true;

    // The new unit must be gone before the old one may run again.
    if (new_started
        || succeeded(backend, host.scope, &["is-active", "--quiet", UNIT]).unwrap_or(false))
        && backend.run(host.scope, &["stop", UNIT]).is_err()
    {
        complete = false;
        notes.push(format!(
            "`systemctl {} stop {UNIT}` failed",
            host.scope.flag().unwrap_or("")
        ));
    }
    if succeeded(backend, host.scope, &["is-active", "--quiet", UNIT]).unwrap_or(false) {
        complete = false;
        notes.push(format!(
            "the new service is still active: run `systemctl {} stop {UNIT}`",
            host.scope.flag().unwrap_or("")
        ));
    }
    let legacy_enabled = legacy.is_some_and(|legacy| legacy.enabled);
    let legacy_active = legacy.is_some_and(|legacy| legacy.active);
    if (new_enabled || (previous_enabled && legacy_enabled))
        && backend.run(host.scope, &["disable", UNIT]).is_err()
    {
        complete = false;
        notes.push(format!(
            "`systemctl {} disable {UNIT}` failed",
            host.scope.flag().unwrap_or("")
        ));
    }
    match previous {
        Some(bytes) => {
            if let Err(error) = write_unit(&host.unit, &String::from_utf8_lossy(bytes)) {
                complete = false;
                notes.push(format!(
                    "could not restore {}: {error}",
                    host.unit.display()
                ));
            }
        }
        None => {
            if let Err(error) = std::fs::remove_file(&host.unit)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                complete = false;
                notes.push(format!("could not remove {}: {error}", host.unit.display()));
            }
        }
    }
    if backend.run(host.scope, &["daemon-reload"]).is_err() {
        complete = false;
        notes.push(format!(
            "`systemctl {} daemon-reload` failed",
            host.scope.flag().unwrap_or("")
        ));
    }
    // Never leave both the system unit and a legacy user unit enabled at boot.
    if previous.is_some()
        && previous_enabled
        && !legacy_enabled
        && backend.run(host.scope, &["enable", UNIT]).is_err()
    {
        complete = false;
        notes.push(format!(
            "the previous unit was enabled at boot and could not be enabled again: run \
             `systemctl {} enable {UNIT}`",
            host.scope.flag().unwrap_or("")
        ));
    }
    // A previous system unit that was running is part of the state being
    // restored, unless the legacy deployment is the one taking over again.
    if previous.is_some()
        && previous_active
        && !legacy_active
        && (backend.run(host.scope, &["start", UNIT]).is_err()
            || !succeeded(backend, host.scope, &["is-active", "--quiet", UNIT]).unwrap_or(false))
    {
        complete = false;
        notes.push(format!(
            "the previous system service was running before the install and is not running \
             now: run `systemctl {} start {UNIT}`",
            host.scope.flag().unwrap_or("")
        ));
    }

    if let Some(legacy) = legacy
        && (legacy_stopped || legacy_removed)
    {
        if let Err(error) = paths::write_atomic(&legacy.path, &legacy.contents, false) {
            complete = false;
            notes.push(format!(
                "could not restore {}: {error}",
                legacy.path.display()
            ));
        }
        if backend.run(Scope::User, &["daemon-reload"]).is_err() {
            complete = false;
            notes.push("`systemctl --user daemon-reload` failed".to_owned());
        }
        let enable = if legacy.enabled {
            ["enable", UNIT]
        } else {
            ["disable", UNIT]
        };
        if backend.run(Scope::User, &enable).is_err() {
            complete = false;
            notes.push(format!("`systemctl --user {} {UNIT}` failed", enable[0]));
        }
        if legacy.active {
            if backend.run(Scope::User, &["start", UNIT]).is_err()
                || !succeeded(backend, Scope::User, &["is-active", "--quiet", UNIT])
                    .unwrap_or(false)
            {
                complete = false;
                notes.push(format!(
                    "the previous service was running before the migration and is not running \
                         now: run `systemctl --user start {UNIT}`"
                ));
            }
        } else if succeeded(backend, Scope::User, &["is-active", "--quiet", UNIT]).unwrap_or(false)
        {
            complete = false;
            notes.push(format!(
                "the previous service was not running before the migration but is running \
                     now: run `systemctl --user stop {UNIT}`"
            ));
        }
    }

    if complete {
        return anyhow::anyhow!(
            "{}",
            tr("service.err.rollback_complete", &[("error", &error)])
        );
    }
    let user_commands = if let Some(legacy) = legacy {
        format!(
            "  sudo systemctl --user daemon-reload\n  sudo systemctl --user {} {UNIT}\n{}",
            if legacy.active { "start" } else { "stop" },
            if legacy.active {
                "  # check: systemctl --user status nico\n"
            } else {
                ""
            }
        )
    } else {
        String::new()
    };
    anyhow::anyhow!(
        "{}",
        tr(
            "service.err.rollback_partial",
            &[
                ("error", &error),
                ("notes", &notes.join("; ")),
                ("unit", &UNIT),
                ("flag", &host.scope.flag().unwrap_or("")),
                ("user_commands", &user_commands),
            ]
        )
    )
}

/// True when the unit file was written by Nico (the marker is present).
pub fn unit_is_ours(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| text.starts_with(UNIT_MARKER))
}

/// Removes the managed unit(s). A hand-written unit is never touched.
pub fn remove_unit() -> Result<bool> {
    let host = host()?;
    let legacy = host
        .legacy
        .as_ref()
        .filter(|path| *path != &host.unit && path.exists());
    // A unit someone else wrote is never ours to remove; leave it alone.
    let legacy = legacy.filter(|legacy| unit_is_ours(legacy));
    // A legacy unit may still be running through its user manager. Never remove
    // its file (or the system unit that replaced it) if it cannot be stopped:
    // an orphaned receiver would keep the lock and the old binary alive.
    if let Some(legacy) = legacy {
        let reachable = Process
            .run(Scope::User, &["show-environment"])
            .is_ok_and(|output| output.status.success());
        if !reachable {
            bail!(
                "{}",
                tr(
                    "service.err.legacy_user_unreachable",
                    &[("path", &legacy.display()), ("unit", &UNIT)]
                )
            );
        }
        let _ = Process.run(Scope::User, &["stop", UNIT]);
        let _ = Process.run(Scope::User, &["disable", UNIT]);
        if Process
            .run(Scope::User, &["is-active", "--quiet", UNIT])
            .is_ok_and(|output| output.status.success())
        {
            bail!(
                "{}",
                tr("service.err.legacy_still_running", &[("unit", &UNIT)])
            );
        }
    }
    let mut removed = false;
    if host.unit.exists() {
        if !unit_is_ours(&host.unit) {
            bail!(
                "{}",
                tr("service.err.not_ours", &[("path", &host.unit.display())])
            );
        }
        std::fs::remove_file(&host.unit).with_context(|| {
            tr(
                "uninstall.err.cannot_remove",
                &[("path", &host.unit.display())],
            )
        })?;
        removed = true;
    }
    if let Some(legacy) = legacy {
        std::fs::remove_file(legacy).with_context(|| {
            tr(
                "uninstall.err.cannot_remove",
                &[("path", &legacy.display())],
            )
        })?;
        removed = true;
    }
    Ok(removed)
}

pub fn daemon_reload() -> Result<()> {
    output_text(&Process, current_scope(), &["daemon-reload"])?;
    Ok(())
}

pub fn enable() -> Result<()> {
    output_text(&Process, current_scope(), &["enable", UNIT])?;
    Ok(())
}

pub fn disable() -> Result<()> {
    output_text(&Process, current_scope(), &["disable", UNIT])?;
    Ok(())
}

pub fn start() -> Result<()> {
    output_text(&Process, current_scope(), &["start", UNIT])?;
    Ok(())
}

pub fn stop() -> Result<()> {
    output_text(&Process, current_scope(), &["stop", UNIT])?;
    Ok(())
}

pub fn restart() -> Result<()> {
    output_text(&Process, current_scope(), &["restart", UNIT])?;
    Ok(())
}

pub fn is_active() -> Result<bool> {
    succeeded(&Process, current_scope(), &["is-active", "--quiet", UNIT])
}

pub fn is_enabled() -> Result<bool> {
    succeeded(&Process, current_scope(), &["is-enabled", "--quiet", UNIT])
}

/// The parsed output of `systemctl show`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServiceStatus {
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub main_pid: u32,
    /// Microseconds since boot when the unit entered its active state.
    pub active_enter_monotonic_us: u64,
    /// cgroup memory in bytes; `None` when systemd reports no value.
    pub memory_current: Option<u64>,
    pub exec_main_status: i32,
    pub result: String,
    /// How often systemd has restarted the unit since it was loaded.
    pub nrestarts: u32,
}

impl ServiceStatus {
    pub fn is_active(&self) -> bool {
        self.active_state == "active"
    }
    pub fn is_failed(&self) -> bool {
        self.active_state == "failed"
    }
    pub fn is_installed(&self) -> bool {
        !matches!(self.load_state.as_str(), "" | "not-found")
    }
    /// Seconds the unit has been active, from the monotonic timestamps.
    pub fn uptime_secs(&self, uptime_us: u64) -> Option<u64> {
        if !self.is_active() || self.active_enter_monotonic_us == 0 {
            return None;
        }
        Some(uptime_us.saturating_sub(self.active_enter_monotonic_us) / 1_000_000)
    }
}

/// Parses `Key=Value` output; unknown keys are ignored.
pub fn parse_show(text: &str) -> ServiceStatus {
    let mut status = ServiceStatus {
        exec_main_status: 0,
        ..ServiceStatus::default()
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "LoadState" => status.load_state = value.to_owned(),
            "ActiveState" => status.active_state = value.to_owned(),
            "SubState" => status.sub_state = value.to_owned(),
            "MainPID" => status.main_pid = value.parse().unwrap_or(0),
            "ActiveEnterTimestampMonotonic" => {
                status.active_enter_monotonic_us = value.parse().unwrap_or(0)
            }
            "ExecMainStatus" => status.exec_main_status = value.parse().unwrap_or(0),
            "NRestarts" => status.nrestarts = value.parse().unwrap_or(0),
            "Result" => status.result = value.to_owned(),
            "MemoryCurrent" => {
                status.memory_current = value.parse::<u64>().ok().filter(|bytes| {
                    // systemd reports "infinity" as the maximum u64.
                    *bytes != u64::MAX && *bytes > 0
                });
            }
            _ => {}
        }
    }
    status
}

const SHOW_PROPERTIES: &str = "LoadState,ActiveState,SubState,MainPID,ActiveEnterTimestampMonotonic,MemoryCurrent,ExecMainStatus,Result,NRestarts";

fn status_in(backend: &dyn Backend, scope: Scope) -> Result<Option<ServiceStatus>> {
    let text = output_text(backend, scope, &["show", UNIT, "-p", SHOW_PROPERTIES])?;
    let status = parse_show(&text);
    Ok(status.is_installed().then_some(status))
}

/// Reads the unit state, or `None` when the unit is not installed.
pub fn status() -> Result<Option<ServiceStatus>> {
    status_in(&Process, current_scope())
}

/// How long a started service must stay up before it counts as healthy.
pub const HEALTH_WINDOW: Duration = Duration::from_secs(8);

/// Starts the unit and requires it to stay up, using the current restart
/// counter as the baseline.
pub fn start_and_verify() -> Result<()> {
    start_in(&Process, current_scope(), HEALTH_WINDOW)
}

/// Restarts the unit and requires it to stay up.
pub fn restart_and_verify() -> Result<()> {
    restart_in(&Process, current_scope(), HEALTH_WINDOW)
}

fn start_in(backend: &dyn Backend, scope: Scope, window: Duration) -> Result<()> {
    let before = status_in(backend, scope)?.map_or(0, |status| status.nrestarts);
    output_text(backend, scope, &["start", UNIT])?;
    wait_healthy(backend, scope, before, window)
}

fn restart_in(backend: &dyn Backend, scope: Scope, window: Duration) -> Result<()> {
    let before = status_in(backend, scope)?.map_or(0, |status| status.nrestarts);
    output_text(backend, scope, &["restart", UNIT])?;
    wait_healthy(backend, scope, before, window)
}

/// Waits until the unit is active, has a process, and has not been restarted.
///
/// `systemctl start` returning success only means systemd accepted the job. With
/// `Type=simple` the unit is `active` as soon as the process is spawned, so a
/// binary that dies immediately (bad configuration, lock conflict, panic) still
/// looks healthy for a moment. Requiring a stable PID and an unchanged restart
/// counter across a window catches exactly that case, including the crash loop
/// `Restart=on-failure` would otherwise hide.
fn wait_healthy(
    backend: &dyn Backend,
    scope: Scope,
    restarts_before: u32,
    window: Duration,
) -> Result<()> {
    let deadline = Instant::now() + window;
    let mut seen_pid = 0u32;
    let mut since = Instant::now();
    let mut last;
    loop {
        match status_in(backend, scope)? {
            Some(status) => {
                last = format!(
                    "state {}/{}, restarts {}",
                    status.active_state, status.sub_state, status.nrestarts
                );
                if status.nrestarts > restarts_before {
                    bail!(
                        "{}",
                        tn(
                            "service.err.restarted",
                            u64::from(status.nrestarts - restarts_before),
                            &[]
                        )
                    );
                }
                if status.is_failed() {
                    bail!(
                        "{}",
                        tr(
                            "service.err.failed_exit",
                            &[("code", &status.exec_main_status)]
                        )
                    );
                }
                if !status.is_active() || status.main_pid == 0 {
                    bail!("{}", tr("service.err.not_running", &[("state", &last)]));
                }
                if status.main_pid != seen_pid {
                    seen_pid = status.main_pid;
                    since = Instant::now();
                }
            }
            None => bail!("{}", t("service.err.unit_disappeared")),
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if seen_pid == 0 {
        bail!("{}", t("service.err.no_process"));
    }
    // The same process must account for nearly the whole window.
    if since.elapsed() + Duration::from_secs(1) < window {
        bail!("{}", tr("service.err.pid_changed", &[("state", &last)]));
    }
    Ok(())
}

/// Microseconds since boot, from `/proc/uptime`; `None` off Linux.
pub fn system_uptime_us() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/uptime").ok()?;
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    Some((seconds * 1_000_000.0) as u64)
}

/// Resident set size of a process in bytes, from `/proc/<pid>/status`.
pub fn process_rss(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb * 1024);
        }
    }
    None
}

/// Whether the user manager keeps running without a login session. A system
/// service does not depend on it.
pub fn linger_enabled() -> Result<Option<bool>> {
    if current_scope() == Scope::System {
        return Ok(Some(true));
    }
    let user = current_user()?;
    let output = Command::new("loginctl")
        .args(["show-user", &user, "-p", "Linger"])
        .output()
        .context("cannot run loginctl")?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    match text.trim().split_once('=').map(|(_, value)| value) {
        Some("yes") => Ok(Some(true)),
        Some("no") => Ok(Some(false)),
        _ => Ok(None),
    }
}

/// Runs `loginctl enable-linger` for the current user; never uses sudo.
pub fn enable_linger() -> Result<()> {
    let user = current_user()?;
    let output = Command::new("loginctl")
        .args(["enable-linger", &user])
        .output()
        .context("cannot run loginctl")?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let detail = if message.is_empty() {
            String::new()
        } else {
            format!(": {message}")
        };
        bail!(
            "{}",
            tr(
                "service.err.linger_failed",
                &[("user", &user), ("detail", &detail)]
            )
        );
    }
    Ok(())
}

fn current_user() -> Result<String> {
    env::var("USER")
        .or_else(|_| env::var("LOGNAME"))
        .or_else(|_| {
            let output = Command::new("id").arg("-un").output()?;
            Ok::<_, std::io::Error>(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        })
        .context("cannot determine the current user name")
}

/// Streams the unit log through journalctl; stdio is inherited so `--follow`
/// behaves like any other log viewer.
pub fn logs(lines: usize, follow: bool) -> Result<()> {
    let mut command = Command::new("journalctl");
    if let Some(flag) = current_scope().flag() {
        command.arg(flag);
    }
    command.arg("-u").arg(UNIT).arg("--no-pager");
    if follow {
        command.arg("--follow");
    } else {
        command.arg("-n").arg(lines.to_string());
    }
    let status = command
        .status()
        .with_context(|| t("service.err.no_journalctl"))?;
    if !status.success() {
        bail!(
            "{}",
            tr("service.err.journalctl_exit", &[("status", &status)])
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn installation() -> Installation {
        Installation {
            binary: PathBuf::from("/home/nico/.local/bin/nico"),
            config: PathBuf::from("/home/nico/.config/nico-agents/config.toml"),
            home: PathBuf::from("/home/nico"),
            environment: Vec::new(),
        }
    }

    #[derive(Default)]
    struct FakeState {
        running: bool,
        enabled: bool,
        pid: u32,
        restarts: u32,
        calls: Vec<(Scope, String)>,
        fail: Vec<String>,
    }

    struct Fake {
        user: RefCell<FakeState>,
        system: RefCell<FakeState>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                user: RefCell::new(FakeState::default()),
                system: RefCell::new(FakeState::default()),
            }
        }
        fn state(&self, scope: Scope) -> &RefCell<FakeState> {
            match scope {
                Scope::User => &self.user,
                Scope::System => &self.system,
            }
        }
        fn fail_on(&self, scope: Scope, args: &str) {
            self.state(scope).borrow_mut().fail.push(args.to_owned());
        }
        fn output(&self, success: bool, text: &str) -> Output {
            let status = if success { 0 } else { 1 };
            Output {
                status: std::os::unix::process::ExitStatusExt::from_raw(status << 8),
                stdout: text.as_bytes().to_vec(),
                stderr: if success {
                    Vec::new()
                } else {
                    text.as_bytes().to_vec()
                },
            }
        }
    }

    impl Backend for Fake {
        fn run(&self, scope: Scope, args: &[&str]) -> Result<Output> {
            let joined = args.join(" ");
            let mut state = self.state(scope).borrow_mut();
            state.calls.push((scope, joined.clone()));
            if state
                .fail
                .iter()
                .any(|f| joined == *f || joined.starts_with(f))
            {
                state
                    .fail
                    .retain(|f| !(joined == *f || joined.starts_with(f)));
                return Ok(self.output(false, "injected failure"));
            }
            match args.first().copied().unwrap_or("") {
                "daemon-reload" | "show-environment" => Ok(self.output(true, "")),
                "enable" => {
                    state.enabled = true;
                    Ok(self.output(true, ""))
                }
                "disable" => {
                    state.enabled = false;
                    Ok(self.output(true, ""))
                }
                "start" | "restart" => {
                    state.pid += 1;
                    state.running = true;
                    Ok(self.output(true, ""))
                }
                "stop" => {
                    state.running = false;
                    Ok(self.output(true, ""))
                }
                "is-active" => Ok(self.output(state.running, "")),
                "is-enabled" => Ok(self.output(state.enabled, "")),
                "show" => {
                    let active = if state.running { "active" } else { "inactive" };
                    let sub = if state.running { "running" } else { "dead" };
                    Ok(self.output(
                        true,
                        &format!(
                            "LoadState=loaded\nActiveState={active}\nSubState={sub}\nMainPID={}\n\
                             ActiveEnterTimestampMonotonic=1\nExecMainStatus=0\nResult=success\n\
                             NRestarts={}\n",
                            state.pid, state.restarts
                        ),
                    ))
                }
                other => panic!("unexpected systemctl command: {other}"),
            }
        }
    }

    fn host(root: &Path) -> Host {
        Host {
            scope: Scope::System,
            unit: root.join("system/nico.service"),
            legacy: Some(root.join("user/nico.service")),
        }
    }

    fn legacy_files(root: &Path, active: bool, enabled: bool) -> Fake {
        std::fs::create_dir_all(root.join("user")).unwrap();
        std::fs::write(
            root.join("user/nico.service"),
            format!("{UNIT_MARKER} legacy\n[Service]\nExecStart=/old serve\n"),
        )
        .unwrap();
        let fake = Fake::new();
        {
            let mut state = fake.user.borrow_mut();
            state.running = active;
            state.enabled = enabled;
            state.pid = 1;
        }
        fake
    }

    fn mode(scope: Scope, fake: &Fake) -> bool {
        fake.state(scope).borrow().running
    }

    #[test]
    fn the_unit_runs_serve_with_the_installed_binary() {
        let unit = unit_contents_in(&installation(), Scope::User);
        assert!(unit.starts_with(UNIT_MARKER));
        assert!(unit.contains("ExecStart=\"/home/nico/.local/bin/nico\" serve"));
        assert!(unit.contains("Environment=HOME=\"/home/nico\""));
        assert!(
            unit.contains("Environment=NICO_CONFIG=\"/home/nico/.config/nico-agents/config.toml\"")
        );
        assert!(unit.contains("WorkingDirectory=/home/nico\n"));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("RestartPreventExitStatus=17"));
        assert!(unit.contains("KillSignal=SIGTERM"));
        assert!(unit.contains("WantedBy=default.target"));
        assert!(!unit.contains("sudo"));
        assert!(!unit.contains("credentials"));
        let root = unit_contents_in(&installation(), Scope::System);
        assert!(root.contains("WantedBy=multi-user.target"));
    }

    #[test]
    fn paths_with_spaces_and_quotes_are_escaped() {
        let installation = Installation {
            binary: PathBuf::from("/opt/Nico Agents/bin/nico"),
            config: PathBuf::from("/home/nico/a \"b\"/config.toml"),
            home: PathBuf::from("/home/nico with % space"),
            environment: vec![
                ("XDG_DATA_HOME".to_owned(), "/data/one two".to_owned()),
                (
                    "DEEPSEEK_API_KEY".to_owned(),
                    "sk-not-in-the-unit".to_owned(),
                ),
                ("NICO_PROVIDER".to_owned(), "deepseek".to_owned()),
            ],
        };
        let unit = unit_contents_in(&installation, Scope::User);
        assert!(unit.contains("WorkingDirectory=/home/nico with %% space\n"));
        assert!(unit.contains("ExecStart=\"/opt/Nico Agents/bin/nico\" serve"));
        assert!(unit.contains("NICO_CONFIG=\"/home/nico/a \\\"b\\\"/config.toml\""));
        assert!(unit.contains("Environment=XDG_DATA_HOME=\"/data/one two\""));
        assert!(unit.contains("Environment=NICO_PROVIDER=\"deepseek\""));
        assert!(!unit.contains("sk-not-in-the-unit"));
        assert!(!unit.contains("DEEPSEEK_API_KEY"));
        assert_eq!(quote_argument("a\\b"), "\"a\\\\b\"");
    }

    #[test]
    fn migration_moves_a_running_legacy_service() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let fake = legacy_files(dir.path(), true, true);
        let legacy_path = host.legacy.clone().unwrap();
        install_with(
            &fake,
            &host,
            &installation(),
            StartMode::No,
            Duration::from_millis(1),
            true,
        )
        .unwrap();
        assert!(!legacy_path.exists(), "legacy unit must be removed");
        assert!(mode(Scope::System, &fake), "the system service must run");
        assert!(fake.system.borrow().enabled);
        assert!(!mode(Scope::User, &fake));
        assert!(host.unit.exists());
    }

    #[test]
    fn a_stopped_legacy_service_stays_stopped_after_migration() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let fake = legacy_files(dir.path(), false, false);
        install_with(
            &fake,
            &host,
            &installation(),
            StartMode::No,
            Duration::from_millis(1),
            true,
        )
        .unwrap();
        assert!(!mode(Scope::System, &fake));
        assert!(fake.system.borrow().enabled, "the new unit is enabled");
        assert!(!mode(Scope::User, &fake));
    }

    #[test]
    fn a_failed_start_restores_the_previous_running_service() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let fake = legacy_files(dir.path(), true, true);
        fake.fail_on(Scope::System, "start nico.service");
        let error = install_with(
            &fake,
            &host,
            &installation(),
            StartMode::Start,
            Duration::from_millis(1),
            true,
        )
        .unwrap_err();
        assert!(error.to_string().contains("restored"), "{error}");
        assert!(mode(Scope::User, &fake), "the legacy service runs again");
        assert!(fake.user.borrow().enabled);
        assert!(!mode(Scope::System, &fake), "no duplicate may remain");
        assert!(!host.unit.exists(), "the new unit is removed");
        assert!(host.legacy.as_ref().unwrap().exists());
    }

    #[test]
    fn a_failed_enable_restores_a_stopped_legacy_service_without_starting_it() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let fake = legacy_files(dir.path(), false, true);
        fake.fail_on(Scope::System, "enable nico.service");
        let error = install_with(
            &fake,
            &host,
            &installation(),
            StartMode::Start,
            Duration::from_millis(1),
            true,
        )
        .unwrap_err();
        assert!(error.to_string().contains("restored"), "{error}");
        assert!(!mode(Scope::User, &fake), "was stopped, stays stopped");
        assert!(fake.user.borrow().enabled, "its enable state is restored");
        assert!(!host.unit.exists());
    }

    #[test]
    fn a_failed_daemon_reload_leaves_the_legacy_service_running() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let fake = legacy_files(dir.path(), true, true);
        fake.fail_on(Scope::System, "daemon-reload");
        let error = install_with(
            &fake,
            &host,
            &installation(),
            StartMode::Start,
            Duration::from_millis(1),
            true,
        )
        .unwrap_err();
        assert!(error.to_string().contains("daemon-reload"), "{error}");
        assert!(mode(Scope::User, &fake), "the legacy service keeps running");
        assert!(!mode(Scope::System, &fake));
        assert!(!host.unit.exists(), "the half-installed unit is removed");
        assert!(host.legacy.as_ref().unwrap().exists());
    }

    #[test]
    fn an_unreachable_user_manager_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let fake = legacy_files(dir.path(), true, true);
        fake.fail_on(Scope::User, "show-environment");
        let error = install_with(
            &fake,
            &host,
            &installation(),
            StartMode::Start,
            Duration::from_millis(1),
            true,
        )
        .unwrap_err();
        assert!(error.to_string().contains("not reachable"), "{error}");
        assert!(mode(Scope::User, &fake));
        assert!(!host.unit.exists());
        assert!(host.legacy.as_ref().unwrap().exists());
    }

    #[test]
    fn a_failed_reinstall_restores_the_running_system_service() {
        let dir = tempfile::tempdir().unwrap();
        let host = Host {
            scope: Scope::System,
            unit: dir.path().join("system/nico.service"),
            legacy: None,
        };
        std::fs::create_dir_all(host.unit.parent().unwrap()).unwrap();
        let old = format!("{UNIT_MARKER} old\n[Service]\nExecStart=/old serve\n");
        std::fs::write(&host.unit, &old).unwrap();
        let fake = Fake::new();
        {
            let mut state = fake.system.borrow_mut();
            state.running = true;
            state.enabled = true;
        }
        fake.fail_on(Scope::System, "start nico.service");
        let error = install_with(
            &fake,
            &host,
            &installation(),
            StartMode::Start,
            Duration::from_millis(1),
            true,
        )
        .unwrap_err();
        assert!(error.to_string().contains("restored"), "{error}");
        assert!(mode(Scope::System, &fake), "the old service runs again");
        assert!(fake.system.borrow().enabled);
        assert_eq!(std::fs::read_to_string(&host.unit).unwrap(), old);
    }

    #[test]
    fn an_incomplete_rollback_reports_manual_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let fake = legacy_files(dir.path(), true, true);
        fake.fail_on(Scope::System, "start nico.service");
        fake.fail_on(Scope::User, "start nico.service");
        let error = install_with(
            &fake,
            &host,
            &installation(),
            StartMode::Start,
            Duration::from_millis(1),
            true,
        )
        .unwrap_err();
        let text = error.to_string();
        assert!(text.contains("Manual recovery"), "{text}");
        assert!(text.contains("systemctl --user"), "{text}");
        assert!(
            !mode(Scope::System, &fake),
            "no duplicate may be left running"
        );
        assert!(
            host.legacy.as_ref().unwrap().exists(),
            "the unit is restored"
        );
        assert!(!mode(Scope::User, &fake), "the legacy start really failed");
    }

    #[test]
    fn dual_unit_rollback_never_leaves_both_running_or_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        std::fs::create_dir_all(host.unit.parent().unwrap()).unwrap();
        let old = format!("{UNIT_MARKER} old\n[Service]\nExecStart=/old serve\n");
        std::fs::write(&host.unit, &old).unwrap();
        let fake = legacy_files(dir.path(), true, true);
        {
            let mut state = fake.system.borrow_mut();
            state.running = true;
            state.enabled = true;
        }
        fake.fail_on(Scope::System, "start nico.service");
        let error = install_with(
            &fake,
            &host,
            &installation(),
            StartMode::Start,
            Duration::from_millis(1),
            true,
        )
        .unwrap_err();
        assert!(error.to_string().contains("restored"), "{error}");
        assert!(
            !(mode(Scope::System, &fake) && mode(Scope::User, &fake)),
            "both services must never run at once"
        );
        assert!(
            !(fake.system.borrow().enabled && fake.user.borrow().enabled),
            "both services must never stay enabled for next boot"
        );
        assert!(mode(Scope::User, &fake), "legacy service resumed");
        assert!(fake.user.borrow().enabled, "legacy service stayed enabled");
        assert!(
            !fake.system.borrow().enabled,
            "system unit must not stay enabled alongside legacy"
        );
    }

    #[test]
    fn a_foreign_unit_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        std::fs::create_dir_all(host.unit.parent().unwrap()).unwrap();
        std::fs::write(&host.unit, "[Unit]\nDescription=mine\n").unwrap();
        let fake = legacy_files(dir.path(), true, true);
        let error = install_with(
            &fake,
            &host,
            &installation(),
            StartMode::Start,
            Duration::from_millis(1),
            true,
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("was not written by Nico"),
            "{error}"
        );
        assert_eq!(
            std::fs::read_to_string(&host.unit).unwrap(),
            "[Unit]\nDescription=mine\n"
        );
        assert!(mode(Scope::User, &fake));
    }

    #[test]
    fn installing_again_after_a_successful_migration_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let fake = legacy_files(dir.path(), true, true);
        install_with(
            &fake,
            &host,
            &installation(),
            StartMode::Start,
            Duration::from_millis(1),
            true,
        )
        .unwrap();
        let first = std::fs::read_to_string(&host.unit).unwrap();
        install_with(
            &fake,
            &host,
            &installation(),
            StartMode::Start,
            Duration::from_millis(1),
            true,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&host.unit).unwrap(), first);
        assert!(mode(Scope::System, &fake));
    }

    #[test]
    fn relative_configuration_paths_are_refused_for_a_service() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "home = \"state\"\nworkspace = \"docs\"\n").unwrap();
        let error = check_config_paths(&config).unwrap_err();
        assert!(error.to_string().contains("relative path"), "{error}");
        std::fs::write(
            &config,
            format!(
                "home = {:?}\nworkspace = {:?}\n",
                dir.path().join("state"),
                dir.path().join("docs")
            ),
        )
        .unwrap();
        check_config_paths(&config).unwrap();
    }

    #[test]
    fn show_output_is_parsed() {
        let text = "LoadState=loaded\nActiveState=active\nSubState=running\nMainPID=1842\n\
                    ActiveEnterTimestampMonotonic=120000000\nMemoryCurrent=7130316\n\
                    ExecMainStatus=0\nResult=success\nNRestarts=2\n";
        let status = parse_show(text);
        assert!(status.is_installed());
        assert!(status.is_active());
        assert_eq!(status.main_pid, 1842);
        assert_eq!(status.uptime_secs(120_000_000 + 3_600_000_000), Some(3600));
        assert_eq!(status.memory_current, Some(7_130_316));
        assert_eq!(status.nrestarts, 2);
        assert!(!status.is_failed());
    }

    #[test]
    fn a_missing_unit_is_not_reported_as_installed() {
        let status = parse_show("LoadState=not-found\nActiveState=inactive\nSubState=dead\n");
        assert!(!status.is_installed());
        let status = parse_show(
            "LoadState=loaded\nActiveState=failed\nSubState=failed\nResult=exit-code\nExecMainStatus=1\nMemoryCurrent=[not set]\n",
        );
        assert!(status.is_installed());
        assert!(status.is_failed());
        assert_eq!(status.memory_current, None);
        assert_eq!(status.exec_main_status, 1);
    }
}
