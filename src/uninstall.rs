//! `nico uninstall`: remove the program, keep the memories.
//!
//! Removing the program is not the same as deleting Nico's life. By default
//! only what the installer created is removed — the service unit, the binary and
//! the compatibility link — while the configuration, the credentials and the
//! whole workspace stay exactly where they are.
//!
//! `--purge` additionally deletes user data, and only after showing the real
//! paths, checking each one is a dedicated Nico directory, and asking for a
//! typed confirmation. Linger is never changed, because other user services may
//! depend on it.

use crate::{
    config::Config,
    i18n::{t, tr},
    install, paths,
    prompt::Terminal,
    service,
    ux::{Accent, Ui},
};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Options {
    pub purge: bool,
    pub yes: bool,
}

pub struct Outcome {
    pub removed_service: bool,
    pub removed_binary: Option<PathBuf>,
    pub kept: Vec<(&'static str, PathBuf)>,
    pub purged: Vec<PathBuf>,
}

/// Resolves a configured path against the home directory, so a relative value
/// in the configuration can never turn a purge into "delete something in the
/// current directory".
fn absolute(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        return path;
    }
    paths::home().map(|home| home.join(&path)).unwrap_or(path)
}

pub fn run(ui: &Ui, options: Options) -> Result<i32> {
    let terminal = Terminal::detect(ui.clone());
    let binary = install::binary_path()?;
    let method = install::method(&binary);
    let config = Config::load().ok();
    let workspace = config
        .as_ref()
        .map(|config| absolute(config.workspace.clone()))
        .or_else(|| paths::default_workspace().ok());
    let state = config
        .as_ref()
        .map(|config| absolute(config.home.clone()))
        .or_else(|| paths::default_state_dir().ok());

    crate::ux::line(format!("  {}", ui.title(&t("uninstall.title"))));
    crate::ux::line("");
    crate::ux::line(format!("  {}", ui.dim(&t("uninstall.intro_1"))));
    crate::ux::line(format!("  {}", ui.dim(&t("uninstall.intro_2"))));
    crate::ux::line("");
    let row_col = [
        t("uninstall.row.configuration"),
        t("uninstall.row.credentials"),
        t("uninstall.row.workspace"),
        t("uninstall.row.runtime_state"),
    ]
    .iter()
    .map(|text| crate::ux::display_width(text))
    .max()
    .unwrap_or(14)
    .max(14);
    let mut kept = Vec::new();
    let mut kept_display = Vec::new();
    if let Some(path) = config.as_ref().map(|config| config.path.clone()) {
        kept.push(("Configuration", path.clone()));
        kept_display.push((t("uninstall.row.configuration"), path));
    }
    if let Ok(dir) = paths::credentials_dir() {
        kept.push(("Credentials", dir.clone()));
        kept_display.push((t("uninstall.row.credentials"), dir));
    }
    if let Some(path) = &workspace {
        kept.push(("Workspace", path.clone()));
        kept_display.push((t("uninstall.row.workspace"), path.clone()));
    }
    if let Some(path) = &state {
        kept.push(("Runtime state", path.clone()));
        kept_display.push((t("uninstall.row.runtime_state"), path.clone()));
    }
    for (label, path) in &kept_display {
        crate::ux::line(ui.row(label, &path.display().to_string(), row_col));
    }
    crate::ux::line("");

    // A plan the operator can read before anything is deleted.
    let mut purge_targets = Vec::new();
    if options.purge {
        for (idx, (label, path)) in kept.iter().enumerate() {
            let disp_label = kept_display[idx].0.clone();
            if *label == "Configuration" {
                let dir = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| path.clone());
                purge_targets.push((disp_label, dir));
            } else {
                purge_targets.push((disp_label, path.clone()));
            }
        }
        crate::ux::line(format!("  {}", ui.fail(&t("uninstall.purge.warning"))));
        for (label, path) in &purge_targets {
            crate::ux::line(ui.row(label, &path.display().to_string(), row_col));
        }
        crate::ux::line("");
        for (label, path) in &purge_targets {
            if !purge_allowed(path) {
                bail!(
                    "{}",
                    tr(
                        "uninstall.err.not_dedicated",
                        &[("label", label), ("path", &path.display())]
                    )
                );
            }
        }
    }

    if !options.yes {
        if !terminal.is_interactive() {
            bail!("{}", t("uninstall.err.needs_confirmation"));
        }
        let question = if options.purge {
            t("uninstall.confirm.purge")
        } else {
            t("uninstall.confirm.keep")
        };
        let expected = if options.purge { "delete" } else { "uninstall" };
        let answer = terminal.text(&question, None)?;
        if answer.trim() != expected {
            crate::ux::line(format!("  {}", ui.dim(&t("uninstall.nothing_removed"))));
            return Ok(1);
        }
    }

    let mut outcome = Outcome {
        removed_service: false,
        removed_binary: None,
        kept,
        purged: Vec::new(),
    };

    // --- service ----------------------------------------------------------
    if service::availability().is_supported() {
        if service::status().ok().flatten().is_some() {
            service::stop()?;
            service::disable()?;
            if service::remove_unit()? {
                let _ = service::daemon_reload();
                outcome.removed_service = true;
                crate::ux::line(format!("  {}", ui.ok(&t("service.unit_removed"))));
            }
        }
    } else {
        crate::ux::line(format!("  {}", ui.dim(&t("uninstall.no_systemd"))));
    }

    // --- binary and link --------------------------------------------------
    if method.updatable() {
        if let Some(link) = install::compatibility_link(&binary)
            && install::is_our_link(&link, &binary)
        {
            std::fs::remove_file(&link)
                .with_context(|| tr("uninstall.err.cannot_remove", &[("path", &link.display())]))?;
            crate::ux::line(format!(
                "  {}",
                ui.ok(&tr("uninstall.removed_path", &[("path", &link.display())]))
            ));
        }
        std::fs::remove_file(&binary).with_context(|| {
            tr(
                "uninstall.err.cannot_remove",
                &[("path", &binary.display())],
            )
        })?;
        outcome.removed_binary = Some(binary.clone());
        crate::ux::line(format!(
            "  {}",
            ui.ok(&tr(
                "uninstall.removed_path",
                &[("path", &binary.display())]
            ))
        ));
    } else {
        crate::ux::line(format!(
            "  {}",
            ui.warn(&format!(
                "{}: {} — {}",
                method.label(),
                method.explanation(),
                t("uninstall.leaving_in_place")
            ))
        ));
    }

    // --- data -------------------------------------------------------------
    if options.purge {
        for (label, path) in &purge_targets {
            match remove_tree(path) {
                Ok(()) => {
                    outcome.purged.push(path.clone());
                    crate::ux::line(format!(
                        "  {}",
                        ui.ok(&tr(
                            "uninstall.deleted_target",
                            &[("label", label), ("path", &path.display())]
                        ))
                    ));
                }
                Err(error) => {
                    crate::ux::line(format!(
                        "  {}",
                        ui.warn(&tr(
                            "uninstall.could_not_delete",
                            &[("path", &path.display()), ("error", &error)]
                        ))
                    ));
                }
            }
        }
    }

    crate::ux::line("");
    if options.purge {
        crate::ux::line(format!("  {}", ui.brand(&t("uninstall.done_purge"))));
    } else {
        crate::art::print(ui, crate::art::Mood::Sleeping, false);
        crate::ux::line(format!("  {}", ui.brand(&t("uninstall.done_keep"))));
        for (label, path) in &kept_display {
            crate::ux::line(ui.row(label, &path.display().to_string(), row_col));
        }
        crate::ux::line("");
        crate::ux::line(format!("  {}", ui.dim(&t("uninstall.reinstall_hint"))));
        if !cfg!(target_os = "linux") {
            crate::ux::line(format!("  {}", ui.dim(&t("uninstall.linger_untouched"))));
        }
    }
    crate::ux::line("");
    Ok(0)
}

/// A directory Nico may delete: an existing, *real* (non-symlink) directory that
/// passes the shared-location checks *and* is recognisably Nico's own — it either
/// contains workspace documents or its path names one of Nico's directories.
pub fn purge_allowed(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    // `is_dir()` follows symlinks; a purge target must be the directory itself,
    // so that a link planted at a Nico-looking path cannot redirect the delete.
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    if !paths::is_removable_workspace(path).unwrap_or(false) {
        return false;
    }
    let has_workspace_documents = ["AGENTS.md", "SOUL.md", "USER.md", "MEMORY.md", "DREAM.md"]
        .iter()
        .any(|name| path.join(name).is_file());
    let nico_named = path.components().any(|component| {
        matches!(
            component.as_os_str().to_str(),
            Some("nico-agents") | Some("nico")
        )
    });
    has_workspace_documents || nico_named
}

fn remove_tree(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    if !purge_allowed(path) {
        bail!(
            "{}",
            tr("uninstall.err.not_managed", &[("path", &path.display())])
        );
    }
    std::fs::remove_dir_all(path)
        .with_context(|| tr("uninstall.err.cannot_delete", &[("path", &path.display())]))
}

/// The paths `--purge` would delete, for the confirmation screen and tests.
pub fn purge_targets() -> Vec<(&'static str, PathBuf)> {
    let config = Config::load().ok();
    let mut targets = Vec::new();
    if let Some(path) = config.as_ref().map(|config| absolute(config.path.clone()))
        && let Some(dir) = path.parent()
    {
        targets.push(("Configuration", dir.to_path_buf()));
    }
    if let Ok(dir) = paths::credentials_dir() {
        targets.push(("Credentials", dir));
    }
    if let Some(path) = config
        .as_ref()
        .map(|config| absolute(config.workspace.clone()))
        .or_else(|| paths::default_workspace().ok())
    {
        targets.push(("Workspace", path));
    }
    if let Some(path) = config
        .as_ref()
        .map(|config| absolute(config.home.clone()))
        .or_else(|| paths::default_state_dir().ok())
    {
        targets.push(("Runtime state", path));
    }
    targets
}

/// Used by the confirmation prompt to show the accent colour on kept paths.
pub fn highlight(ui: &Ui, text: &str) -> String {
    ui.accent(Accent::Bold, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_dedicated_directories_may_be_purged() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("nico-workspace");
        std::fs::create_dir_all(workspace.join("sessions")).unwrap();
        std::fs::write(workspace.join("SOUL.md"), b"identity").unwrap();
        assert!(purge_allowed(&workspace));
        // A plain directory that is not Nico's is never a target, even with a
        // plausible name.
        let shared = dir.path().join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        assert!(!purge_allowed(&shared));
        assert!(!purge_allowed(Path::new("relative")));
        assert!(!purge_allowed(Path::new("/")));
        // A file is never a purge target.
        let file = dir.path().join("file");
        std::fs::write(&file, b"x").unwrap();
        assert!(!purge_allowed(&file));
    }

    #[test]
    fn purge_refuses_a_directory_that_holds_the_home_directory() {
        let home = paths::home().unwrap();
        assert!(!purge_allowed(&home));
    }

    #[test]
    fn removal_requires_a_managed_directory() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        assert!(remove_tree(&shared).is_err());
        let workspace = dir.path().join("nico-workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("MEMORY.md"), b"notes").unwrap();
        remove_tree(&workspace).unwrap();
        assert!(!workspace.exists());
    }

    #[test]
    fn a_symlinked_directory_is_never_purged() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nico-workspace");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("MEMORY.md"), b"notes").unwrap();
        #[cfg(unix)]
        {
            let link = dir.path().join("nico-link");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(
                !purge_allowed(&link),
                "a symlink must never be treated as the directory itself"
            );
            assert!(remove_tree(&link).is_err());
            assert!(target.exists(), "the target must survive");
        }
        assert!(purge_allowed(&target));
    }

    #[test]
    fn purge_targets_are_absolute() {
        for (label, path) in purge_targets() {
            assert!(path.is_absolute(), "{label}: {}", path.display());
        }
    }
}
