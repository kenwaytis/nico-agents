//! Where Nico keeps its files.
//!
//! One place for the XDG conventions, so configuration, credentials, runtime
//! state and the workspace are derived the same way everywhere and the defaults
//! a fresh installation writes match what the runtime reads back.
//!
//! On Unix the code follows XDG (`XDG_CONFIG_HOME`, `XDG_DATA_HOME`,
//! `XDG_STATE_HOME`). `HOME` — or `USERPROFILE` where `HOME` is not set — is
//! only the base for those defaults. Windows is not a supported service target,
//! but the binary still runs there for development.

use crate::i18n::{t, tr};
use anyhow::{Context, Result, bail};
use std::{
    env,
    path::{Component, Path, PathBuf},
};

/// The user's home directory.
pub fn home() -> Result<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .with_context(|| t("paths.err.no_home"))
}

fn xdg(name: &str, fallback: &str) -> Result<PathBuf> {
    if let Some(value) = env::var_os(name)
        && Path::new(&value).is_absolute()
    {
        return Ok(PathBuf::from(value));
    }
    Ok(home()?.join(fallback))
}

/// `~/.config` (or `$XDG_CONFIG_HOME`).
pub fn config_home() -> Result<PathBuf> {
    xdg("XDG_CONFIG_HOME", ".config")
}

/// `~/.local/share` (or `$XDG_DATA_HOME`).
pub fn data_home() -> Result<PathBuf> {
    xdg("XDG_DATA_HOME", ".local/share")
}

/// `~/.local/state` (or `$XDG_STATE_HOME`).
pub fn state_home() -> Result<PathBuf> {
    xdg("XDG_STATE_HOME", ".local/state")
}

/// The configuration file: `$NICO_CONFIG`, else `~/.config/nico-agents/config.toml`.
pub fn config_file() -> Result<PathBuf> {
    if let Some(path) = env::var_os("NICO_CONFIG")
        && !path.is_empty()
    {
        return Ok(PathBuf::from(path));
    }
    Ok(config_home()?.join("nico-agents").join("config.toml"))
}

/// Default runtime state directory (`~/.local/state/nico`).
pub fn default_state_dir() -> Result<PathBuf> {
    Ok(state_home()?.join("nico"))
}

/// Default workspace (`~/.local/share/nico-agents/workspace`).
pub fn default_workspace() -> Result<PathBuf> {
    Ok(data_home()?.join("nico-agents").join("workspace"))
}

/// Default private credential store (`~/.local/share/nico-agents/credentials`).
pub fn credentials_dir() -> Result<PathBuf> {
    Ok(data_home()?.join("nico-agents").join("credentials"))
}

/// Environment variables that select where one Nico instance keeps its data.
/// They are passed to the background service, so the CLI and the service read
/// and write the same documents.
pub const SERVICE_PATH_VARS: &[&str] = &[
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "NICO_CONFIG",
    "NICO_HOME",
    "NICO_WORKSPACE",
    "NICO_DOCS",
    "NICO_SESSIONS",
];

/// Non-secret configuration overrides that select the same model and endpoints
/// for the service as for the CLI. Credentials are deliberately absent: they
/// belong in the credential store, never in a world-readable unit file.
pub const SERVICE_INSTANCE_VARS: &[&str] = &[
    "NICO_PROVIDER",
    "NICO_MODEL",
    "NICO_REASONING_EFFORT",
    "NICO_DEEPSEEK_BASE",
    "NICO_OPENAI_BASE",
    "NICO_OPENAI_AUTH_BASE",
    "NICO_WEB_ENABLED",
];

/// The environment a service unit inherits from the installing shell.
///
/// A path variable that is relative cannot mean the same thing to the CLI (which
/// runs in the operator's working directory) and to systemd (which runs the unit
/// in `WorkingDirectory=`), so it is refused with an actionable message instead
/// of being silently reinterpreted.
pub fn service_environment() -> Result<Vec<(String, String)>> {
    service_environment_from(|name| env::var_os(name))
}

fn service_environment_from(
    mut get: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> Result<Vec<(String, String)>> {
    let mut vars = Vec::new();
    for name in SERVICE_PATH_VARS.iter().chain(SERVICE_INSTANCE_VARS) {
        let Some(value) = get(name) else {
            continue;
        };
        let value = value
            .into_string()
            .map_err(|_| anyhow::anyhow!("{name} is not valid UTF-8"))?;
        if value.is_empty() {
            continue;
        }
        if SERVICE_PATH_VARS.contains(name) && !Path::new(&value).is_absolute() {
            // `paths::xdg` ignores a relative XDG value and falls back to HOME;
            // the service must do the same, not invent a different directory.
            if name.starts_with("XDG_") {
                continue;
            }
            bail!(
                "{}",
                tr(
                    "paths.err.relative_service_var",
                    &[("name", name), ("value", &value)]
                )
            );
        }
        vars.push((name.to_string(), value));
    }
    Ok(vars)
}

/// Expands a leading `~` and makes a relative path absolute against the home
/// directory, so a configuration file stays readable without being fragile.
pub fn expand(value: &str) -> Result<PathBuf> {
    let path = expand_tilde(value)?;
    if path.is_absolute() {
        return Ok(path);
    }
    Ok(home()?.join(path))
}

/// Expands a leading `~` only; relative paths are left alone so an existing
/// configuration keeps resolving the way it did before.
pub fn expand_tilde(value: &str) -> Result<PathBuf> {
    let path = Path::new(value);
    if let Ok(rest) = path.strip_prefix("~") {
        let home = home()?;
        return Ok(if rest.as_os_str().is_empty() {
            home
        } else {
            home.join(rest)
        });
    }
    Ok(path.to_path_buf())
}

/// Replaces a file atomically: temporary file in the same directory, synced,
/// then renamed over the target. A crash never leaves a half-written file.
pub fn write_atomic(path: &Path, bytes: &[u8], private: bool) -> Result<()> {
    let _ = private;
    use std::io::Write as _;
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&dir)
        .with_context(|| tr("common.err.cannot_create", &[("path", &dir.display())]))?;
    let temp = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "nico".to_owned()),
        std::process::id()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(if private { 0o600 } else { 0o644 });
    }
    let result = (|| -> Result<()> {
        let mut file = options
            .open(&temp)
            .with_context(|| format!("cannot create {}", temp.display()))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, path)
            .with_context(|| format!("cannot replace {}", path.display()))?;
        #[cfg(unix)]
        std::fs::File::open(&dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// A workspace path that is safe to delete: never the home directory, never an
/// ancestor of it, never a filesystem root or a shallow system directory.
pub fn is_removable_workspace(path: &Path) -> Result<bool> {
    // A relative path is rejected before anything resolves it: deleting what it
    // happens to point at from the current directory is never intended.
    if !path.is_absolute() {
        bail!(
            "workspace path must be absolute to be removed: {}",
            path.display()
        );
    }
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if path.parent().is_none() {
        return Ok(false);
    }
    let home = home()?
        .canonicalize()
        .unwrap_or_else(|_| home().unwrap_or_default());
    if path == home || home.starts_with(&path) {
        return Ok(false);
    }
    // Refuse obviously shared locations even when they are below the home
    // directory: a workspace must be a dedicated directory.
    let protected = [
        ".config",
        ".local",
        ".local/share",
        ".local/state",
        "Documents",
        "Desktop",
        "Downloads",
    ];
    for name in protected {
        if path.ends_with(name) {
            return Ok(false);
        }
    }
    let depth = path
        .components()
        .filter(|component| matches!(component, Component::Normal(_)))
        .count();
    Ok(depth >= 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_environment_keeps_paths_and_refuses_relative_ones() {
        use std::ffi::OsString;
        let vars = service_environment_from(|name| match name {
            "XDG_DATA_HOME" => Some(OsString::from("/data/nico")),
            // Relative XDG values are ignored by the CLI, so the service omits
            // them instead of failing.
            "XDG_STATE_HOME" => Some(OsString::from("state")),
            "NICO_PROVIDER" => Some(OsString::from("deepseek")),
            "DEEPSEEK_API_KEY" => Some(OsString::from("sk-never")),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            vars,
            vec![
                ("XDG_DATA_HOME".to_owned(), "/data/nico".to_owned()),
                ("NICO_PROVIDER".to_owned(), "deepseek".to_owned()),
            ]
        );
        let error = service_environment_from(|name| {
            (name == "NICO_CONFIG").then(|| OsString::from("config.toml"))
        })
        .unwrap_err();
        assert!(error.to_string().contains("absolute path"), "{error}");
    }

    #[test]
    fn tilde_and_relative_paths_expand() {
        let home = home().unwrap();
        assert_eq!(expand("~/nico").unwrap(), home.join("nico"));
        assert_eq!(expand("nico").unwrap(), home.join("nico"));
        assert_eq!(expand_tilde("nico").unwrap(), PathBuf::from("nico"));
        assert_eq!(expand_tilde("~/nico").unwrap(), home.join("nico"));
        let absolute = if cfg!(windows) {
            PathBuf::from("C:\\nico")
        } else {
            PathBuf::from("/var/lib/nico")
        };
        assert_eq!(expand(&absolute.to_string_lossy()).unwrap(), absolute);
    }

    #[test]
    fn atomic_writes_replace_and_leave_no_temporaries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/file.txt");
        write_atomic(&path, b"one", false).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one");
        write_atomic(&path, b"two", true).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path().join("nested"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains("tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn shallow_and_shared_directories_are_not_removable() {
        let home = home().unwrap();
        assert!(!is_removable_workspace(&home).unwrap());
        assert!(!is_removable_workspace(&home.join(".config")).unwrap());
        assert!(!is_removable_workspace(&home.join(".local/share")).unwrap());
        assert!(is_removable_workspace(&home.join("nico-workspace")).unwrap());
        assert!(is_removable_workspace(&home.join(".local/share/nico-agents/workspace")).unwrap());
        // A relative path is never removable: it would resolve unpredictably.
        assert!(is_removable_workspace(Path::new("docs")).is_err());
    }
}
