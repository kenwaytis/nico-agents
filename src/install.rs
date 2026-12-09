//! Installation identity and safe binary replacement.
//!
//! `update` and `uninstall` both need the same answers: where is the running
//! binary, how was it installed, and may Nico replace or remove it? The rules
//! are conservative — a cargo installation or a distribution package is never
//! overwritten, and a swap always keeps the previous binary until the new one
//! has proven that it starts.

use crate::{
    paths,
    prompt::Terminal,
    ux::{Accent, Ui},
};
use anyhow::{Context, Result, bail};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// Where the program came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Method {
    /// Installed by `install.sh` (`~/.local/bin/nico`, or `/usr/local/bin/nico`
    /// for root).
    Managed,
    /// `cargo install` into `~/.cargo/bin`.
    Cargo,
    /// A distribution or system package (`/usr/bin`, Nix, ...).
    System,
    /// Somewhere else; updatable only when the directory is writable.
    Other,
}

impl Method {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Managed => "installed by install.sh",
            Self::Cargo => "installed with cargo",
            Self::System => "installed by a package manager",
            Self::Other => "installed manually",
        }
    }

    pub fn updatable(&self) -> bool {
        matches!(self, Self::Managed | Self::Other)
    }

    pub fn explanation(&self) -> String {
        match self {
            Self::Managed => "Nico manages this installation and can update it.".to_owned(),
            Self::Cargo => {
                "This copy was installed with cargo; update it with `cargo install nico-agents --force` \
                 instead of `nico update`."
                    .to_owned()
            }
            Self::System => {
                "This copy belongs to a package manager; update it with that package manager \
                 instead of `nico update`."
                    .to_owned()
            }
            Self::Other => "This copy was installed manually.".to_owned(),
        }
    }
}

/// The real binary behind any symlink the operator is running.
pub fn binary_path() -> Result<PathBuf> {
    let path = std::env::current_exe().context("cannot determine the running binary path")?;
    Ok(path.canonicalize().unwrap_or(path))
}

/// Classifies an installation by location.
pub fn method(binary: &Path) -> Method {
    let cargo = paths::home().ok().map(|home| home.join(".cargo/bin"));
    if cargo.is_some_and(|cargo| binary.starts_with(cargo)) {
        return Method::Cargo;
    }
    let local = paths::home().ok().map(|home| home.join(".local"));
    if local.is_some_and(|local| binary.starts_with(&local)) {
        return Method::Managed;
    }
    // `/usr/local/bin` is where the installer puts root's binary; no package
    // manager owns it, so `update` may replace what lives there.
    if binary.starts_with("/usr/local/bin") {
        return Method::Managed;
    }
    let system_roots = [
        "/usr/bin",
        "/usr/sbin",
        "/bin",
        "/sbin",
        "/usr/local",
        "/nix",
        "/opt",
    ];
    if system_roots.iter().any(|root| binary.starts_with(root)) {
        return Method::System;
    }
    Method::Other
}

/// True when a directory accepts new files from this user.
pub fn directory_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".nico-probe.{}", std::process::id()));
    match std::fs::write(&probe, b"probe") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Writes a new binary next to the target, so the final rename stays on one
/// filesystem and is therefore atomic.
pub fn stage(target: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let dir = target
        .parent()
        .context("the installed binary has no parent directory")?;
    if !directory_writable(dir) {
        bail!(
            "{} is not writable; reinstall with the installer or use sudo yourself",
            dir.display()
        );
    }
    let staged = dir.join(format!(
        ".{}.new.{}",
        target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "nico".to_owned()),
        std::process::id()
    ));
    let _ = std::fs::remove_file(&staged);
    std::fs::write(&staged, bytes).with_context(|| format!("cannot write {}", staged.display()))?;
    set_executable(&staged)?;
    Ok(staged)
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)?.permissions().mode() | 0o755;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<()> {
    Ok(())
}

/// Runs `--version` on a candidate binary and checks the version it reports.
pub fn smoke_test(candidate: &Path, expected_version: &str) -> Result<String> {
    let output = Command::new(candidate)
        .arg("--version")
        .output()
        .with_context(|| format!("cannot execute {}", candidate.display()))?;
    if !output.status.success() {
        bail!("`--version` exited with {}", output.status);
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !text.contains(expected_version) {
        bail!("the new binary reports `{text}`, expected version {expected_version}");
    }
    Ok(text)
}

/// Replaces `target` with `staged`, keeping a copy of the previous binary.
///
/// Returns the backup path. The rename happens last, so an interrupted swap
/// leaves either the old or the new binary, never a partial file.
pub fn swap(target: &Path, staged: &Path) -> Result<PathBuf> {
    let backup = target.with_file_name(format!(
        "{}.prev",
        target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "nico".to_owned())
    ));
    std::fs::copy(target, &backup).with_context(|| {
        format!(
            "cannot back up {} to {}",
            target.display(),
            backup.display()
        )
    })?;
    let _ = set_executable(&backup);
    #[cfg(windows)]
    std::fs::remove_file(target).ok();
    std::fs::rename(staged, target).with_context(|| {
        format!(
            "cannot replace {} (the previous binary is still at {})",
            target.display(),
            backup.display()
        )
    })?;
    Ok(backup)
}

/// Puts the previous binary back after a failed start.
pub fn restore(target: &Path, backup: &Path) -> Result<()> {
    let staging = target.with_file_name(format!(
        "{}.rollback",
        target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "nico".to_owned())
    ));
    std::fs::copy(backup, &staging)
        .with_context(|| format!("cannot copy {} back", backup.display()))?;
    set_executable(&staging)?;
    #[cfg(windows)]
    std::fs::remove_file(target).ok();
    std::fs::rename(&staging, target)
        .with_context(|| format!("cannot restore {}", target.display()))?;
    Ok(())
}

/// Asks before replacing the installed binary.
pub fn confirm_update(ui: &Ui, version: &str, binary: &Path) -> Result<bool> {
    let terminal = Terminal::detect(ui.clone());
    if !terminal.is_interactive() {
        bail!("confirming an update needs a terminal; pass --yes to run unattended");
    }
    terminal.say(format!(
        "  {}",
        ui.dim(&format!(
            "{} will be replaced by v{version}.",
            binary.display()
        ))
    ));
    terminal.confirm("Install this update now?", true)
}

/// A human-readable line for `nico status`/`doctor`.
pub fn describe_installation() -> String {
    match (binary_path(), paths::home()) {
        (Ok(binary), _) => format!("{} ({})", binary.display(), method(&binary).label()),
        (Err(error), _) => error.to_string(),
    }
}

/// Whether a `nico-agents` compatibility link exists next to `nico`.
pub fn compatibility_link(binary: &Path) -> Option<PathBuf> {
    let link = binary.with_file_name("nico-agents");
    link.exists().then_some(link)
}

/// Creates or refreshes the `nico-agents` link next to the binary.
///
/// The link keeps existing deployments working after the command was renamed;
/// it is never a second copy of the binary.
#[cfg(unix)]
pub fn link_compatibility(binary: &Path) -> Result<PathBuf> {
    let link = binary.with_file_name("nico-agents");
    if link.exists() || link.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&link);
    }
    std::os::unix::fs::symlink(binary.file_name().context("invalid binary path")?, &link)
        .with_context(|| format!("cannot create {}", link.display()))?;
    Ok(link)
}

#[cfg(not(unix))]
pub fn link_compatibility(binary: &Path) -> Result<PathBuf> {
    // Windows has no portable symlink without extra privileges; copy instead.
    let link = binary.with_file_name("nico-agents.exe");
    if std::fs::copy(binary, &link).is_err() {
        return Err(anyhow::anyhow!(
            "cannot create the compatibility copy {}",
            link.display()
        ));
    }
    Ok(link)
}

/// Marks the compatibility link for removal only if it points at our binary.
pub fn is_our_link(link: &Path, binary: &Path) -> bool {
    match std::fs::read_link(link) {
        Ok(target) => {
            let resolved = if target.is_absolute() {
                target
            } else {
                link.parent().map(|dir| dir.join(&target)).unwrap_or(target)
            };
            resolved.canonicalize().ok() == binary.canonicalize().ok()
        }
        Err(_) => false,
    }
}

/// The green check used by install/update output.
pub fn tick(ui: &Ui, text: &str) -> String {
    format!("{} {text}", ui.accent(Accent::Green, ui.symbol("check")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installations_are_classified_by_location() {
        let home = paths::home().unwrap();
        assert_eq!(method(&home.join(".cargo/bin/nico")), Method::Cargo);
        assert_eq!(method(&home.join(".local/bin/nico")), Method::Managed);
        assert_eq!(method(Path::new("/usr/bin/nico")), Method::System);
        assert_eq!(method(Path::new("/usr/local/bin/nico")), Method::Managed);
        assert_eq!(method(Path::new("/usr/local/share/nico")), Method::System);
        assert_eq!(method(Path::new("/srv/nicobin/nico")), Method::Other);
        assert!(!Method::Cargo.updatable());
        assert!(!Method::System.updatable());
        assert!(Method::Managed.updatable());
        assert!(Method::Other.updatable());
        assert!(Method::Cargo.explanation().contains("cargo install"));
        assert!(Method::System.explanation().contains("package manager"));
    }

    #[test]
    fn a_failed_smoke_test_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake");
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        let _ = set_executable(&script);
        let error = smoke_test(&script, "9.9.9").unwrap_err();
        // Either it produced no output or it did not report the version.
        assert!(!error.to_string().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_swap_keeps_a_usable_backup() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nico");
        std::fs::write(&target, b"old").unwrap();
        set_executable(&target).unwrap();
        let staged = stage(&target, b"new").unwrap();
        let backup = swap(&target, &staged).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "old");
        assert!(
            !staged.exists(),
            "the staged file must be consumed by the rename"
        );
        restore(&target, &backup).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
    }

    #[cfg(unix)]
    #[test]
    fn the_compatibility_link_points_at_the_binary() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("nico");
        std::fs::write(&binary, b"bin").unwrap();
        let link = link_compatibility(&binary).unwrap();
        assert_eq!(link.file_name().unwrap(), "nico-agents");
        assert!(is_our_link(&link, &binary));
        let other = dir.path().join("other");
        std::fs::write(&other, b"x").unwrap();
        assert!(!is_our_link(&link, &other));
        assert_eq!(compatibility_link(&binary), Some(link));
    }
}
