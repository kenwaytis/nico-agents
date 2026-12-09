//! Background service lifecycle: a systemd user unit and nothing else.
//!
//! Nico does not implement a daemon manager. On Linux it installs one user unit
//! (`~/.config/systemd/user/nico.service`), lets systemd own start/stop/restart
//! and reads state back from `systemctl`. Everywhere else the commands report
//! what is missing and point at `nico serve` instead of pretending to work.
//!
//! Logs go to journald: the receiver writes plain lines, no art and no
//! animation, because a service log is not a terminal.

use crate::paths;
use anyhow::{Context, Result, bail};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

pub const UNIT: &str = "nico.service";
/// Written into the unit so `nico service uninstall` never removes a file the
/// operator wrote by hand.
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
}

fn systemctl(args: &[&str]) -> Result<std::process::Output> {
    let output = Command::new("systemctl")
        .arg("--user")
        .arg("--no-pager")
        .args(args)
        .output()
        .with_context(|| format!("cannot run `systemctl --user {}`", args.join(" ")))?;
    Ok(output)
}

fn systemctl_ok(args: &[&str]) -> Result<bool> {
    Ok(systemctl(args)?.status.success())
}

fn systemctl_text(args: &[&str]) -> Result<String> {
    let output = systemctl(args)?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        bail!(
            "`systemctl --user {}` failed: {}",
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

/// Detects a usable systemd user manager.
pub fn availability() -> Availability {
    if !cfg!(target_os = "linux") {
        return Availability::Unsupported("this platform has no systemd user services".to_owned());
    }
    if Command::new("systemctl").arg("--version").output().is_err() {
        return Availability::Unsupported(
            "systemctl was not found; use your own supervisor if you want a service".to_owned(),
        );
    }
    match systemctl(&["show-environment"]) {
        Ok(output) if output.status.success() => Availability::Systemd,
        Ok(_) => Availability::Unsupported(
            "no systemd user manager is reachable for this user (is there a login session?)"
                .to_owned(),
        ),
        Err(error) => Availability::Unsupported(error.to_string()),
    }
}

/// `~/.config/systemd/user/nico.service`.
pub fn unit_path() -> Result<PathBuf> {
    Ok(paths::config_home()?.join("systemd/user").join(UNIT))
}

/// Quotes one argument for an `ExecStart=` line.
pub fn quote_argument(value: &str) -> String {
    let quoted = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{quoted}\"")
}

/// The unit file contents for this installation.
pub fn unit_contents(installation: &Installation) -> String {
    let exec = format!(
        "{} serve",
        quote_argument(&installation.binary.to_string_lossy())
    );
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
         ExecStart={exec}\n\
         WorkingDirectory={}\n\
         Environment=NICO_CONFIG={}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         RestartPreventExitStatus={ALREADY_RUNNING_EXIT}\n\
         TimeoutStopSec=20\n\
         KillSignal=SIGTERM\n\
         NoNewPrivileges=true\n\
         PrivateTmp=true\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        installation.home.to_string_lossy().replace('%', "%%"),
        quote_argument(&installation.config.to_string_lossy()),
    )
}

/// Writes the unit atomically, creating the directory when needed.
pub fn install_unit(installation: &Installation) -> Result<PathBuf> {
    let path = unit_path()?;
    let dir = path
        .parent()
        .context("the unit path has no parent directory")?;
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let temp = dir.join(format!(".{UNIT}.{}.tmp", std::process::id()));
    std::fs::write(&temp, unit_contents(installation))
        .with_context(|| format!("cannot write {}", temp.display()))?;
    std::fs::rename(&temp, &path)
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&temp);
        })
        .with_context(|| format!("cannot install {}", path.display()))?;
    Ok(path)
}

/// True when the unit file was written by Nico (the marker is present).
pub fn unit_is_ours(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| text.starts_with(UNIT_MARKER))
}

/// Removes the unit if Nico owns it; leaves a hand-written unit alone.
pub fn remove_unit() -> Result<bool> {
    let path = unit_path()?;
    if !path.exists() {
        return Ok(false);
    }
    if !unit_is_ours(&path) {
        bail!(
            "{} was not written by Nico; leaving it in place",
            path.display()
        );
    }
    std::fs::remove_file(&path).with_context(|| format!("cannot remove {}", path.display()))?;
    Ok(true)
}

pub fn daemon_reload() -> Result<()> {
    systemctl_text(&["daemon-reload"])?;
    Ok(())
}

pub fn enable() -> Result<()> {
    systemctl_text(&["enable", UNIT])?;
    Ok(())
}

pub fn disable() -> Result<()> {
    systemctl_text(&["disable", UNIT])?;
    Ok(())
}

pub fn start() -> Result<()> {
    systemctl_text(&["start", UNIT])?;
    Ok(())
}

pub fn stop() -> Result<()> {
    systemctl_text(&["stop", UNIT])?;
    Ok(())
}

pub fn restart() -> Result<()> {
    systemctl_text(&["restart", UNIT])?;
    Ok(())
}

pub fn is_active() -> Result<bool> {
    systemctl_ok(&["is-active", "--quiet", UNIT])
}

pub fn is_enabled() -> Result<bool> {
    systemctl_ok(&["is-enabled", "--quiet", UNIT])
}

/// The parsed output of `systemctl --user show`.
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

/// Reads the unit state, or `None` when the unit is not installed.
pub fn status() -> Result<Option<ServiceStatus>> {
    let text = systemctl_text(&["show", UNIT, "-p", SHOW_PROPERTIES])?;
    let status = parse_show(&text);
    Ok(status.is_installed().then_some(status))
}

/// How long a restarted service must stay up before it counts as healthy.
pub const HEALTH_WINDOW: Duration = Duration::from_secs(8);

/// Starts the unit and requires it to stay up, using the current restart
/// counter as the baseline.
pub fn start_and_verify() -> Result<()> {
    let before = status()?.map_or(0, |status| status.nrestarts);
    start()?;
    wait_healthy(before, HEALTH_WINDOW)
}

/// Restarts the unit and requires it to stay up.
pub fn restart_and_verify() -> Result<()> {
    let before = status()?.map_or(0, |status| status.nrestarts);
    restart()?;
    wait_healthy(before, HEALTH_WINDOW)
}

/// Waits until the unit is active, has a process, and has not been restarted.
///
/// `systemctl start` returning success only means systemd accepted the job. With
/// `Type=simple` the unit is `active` as soon as the process is spawned, so a
/// binary that dies immediately (bad configuration, lock conflict, panic) still
/// looks healthy for a moment. Requiring a stable PID and an unchanged restart
/// counter across a window catches exactly that case, including the crash loop
/// `Restart=on-failure` would otherwise hide.
pub fn wait_healthy(restarts_before: u32, window: Duration) -> Result<()> {
    let deadline = Instant::now() + window;
    let mut seen_pid = 0u32;
    let mut since = Instant::now();
    let mut last = String::from("no status reported");
    while Instant::now() < deadline {
        match status()? {
            Some(status) => {
                last = format!(
                    "state {}/{}, restarts {}",
                    status.active_state, status.sub_state, status.nrestarts
                );
                if status.nrestarts > restarts_before {
                    bail!(
                        "the service restarted {} time(s): `nico logs` shows why",
                        status.nrestarts - restarts_before
                    );
                }
                if status.is_failed() {
                    bail!(
                        "the service failed with exit status {}: `nico logs` shows why",
                        status.exec_main_status
                    );
                }
                if !status.is_active() || status.main_pid == 0 {
                    bail!("the service is not running ({last})");
                }
                if status.main_pid != seen_pid {
                    seen_pid = status.main_pid;
                    since = Instant::now();
                }
            }
            None => bail!("the unit disappeared from systemd"),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if seen_pid == 0 {
        bail!("the service never produced a process");
    }
    // The same process must account for nearly the whole window.
    if since.elapsed() + Duration::from_secs(1) < window {
        bail!("the service process changed during the check ({last})");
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

/// Whether the user manager keeps running without a login session.
pub fn linger_enabled() -> Result<Option<bool>> {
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
        bail!(
            "`loginctl enable-linger {user}` failed{}; run it yourself if you want Nico to start at boot",
            if message.is_empty() {
                String::new()
            } else {
                format!(": {message}")
            }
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
    command.arg("--user").arg("-u").arg(UNIT).arg("--no-pager");
    if follow {
        command.arg("--follow");
    } else {
        command.arg("-n").arg(lines.to_string());
    }
    let status = command
        .status()
        .context("cannot run journalctl (is systemd-journald available?)")?;
    if !status.success() {
        bail!("journalctl exited with {status}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installation() -> Installation {
        Installation {
            binary: PathBuf::from("/home/nico/.local/bin/nico"),
            config: PathBuf::from("/home/nico/.config/nico-agents/config.toml"),
            home: PathBuf::from("/home/nico"),
        }
    }

    #[test]
    fn the_unit_runs_serve_with_the_installed_binary() {
        let unit = unit_contents(&installation());
        assert!(unit.starts_with(UNIT_MARKER));
        assert!(unit.contains("ExecStart=\"/home/nico/.local/bin/nico\" serve"));
        assert!(
            unit.contains("Environment=NICO_CONFIG=\"/home/nico/.config/nico-agents/config.toml\"")
        );
        assert!(unit.contains("WorkingDirectory=/home/nico\n"));
        assert!(unit.contains("Restart=on-failure"));
        // A duplicate start is not a failure to retry: without this, a second
        // receiver would restart every five seconds forever.
        assert!(unit.contains("RestartPreventExitStatus=17"));
        assert!(unit.contains("KillSignal=SIGTERM"));
        assert!(unit.contains("WantedBy=default.target"));
        assert!(!unit.contains("sudo"));
        // No credential path ends up in the unit.
        assert!(!unit.contains("credentials"));
    }

    #[test]
    fn paths_with_spaces_and_quotes_are_escaped() {
        let installation = Installation {
            binary: PathBuf::from("/opt/Nico Agents/bin/nico"),
            config: PathBuf::from("/home/nico/a \"b\"/config.toml"),
            home: PathBuf::from("/home/nico with % space"),
        };
        let unit = unit_contents(&installation);
        assert!(unit.contains("WorkingDirectory=/home/nico with %% space\n"));
        assert!(unit.contains("ExecStart=\"/opt/Nico Agents/bin/nico\" serve"));
        assert!(unit.contains("NICO_CONFIG=\"/home/nico/a \\\"b\\\"/config.toml\""));
        assert_eq!(quote_argument("a\\b"), "\"a\\\\b\"");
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
