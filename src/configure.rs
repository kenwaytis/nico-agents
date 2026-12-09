//! Reading, showing and changing the configuration file.
//!
//! `nico config` is the second half of the setup story: `setup` writes a first
//! configuration, `config` shows and edits it later. Edits are surgical — the
//! file is text the operator owns, so a change rewrites only the affected
//! `key = value` line and leaves comments, ordering and unknown keys alone.
//!
//! Every change is validated before it is written: the new text is parsed as
//! TOML *and* loaded through the same code path the runtime uses, so a value
//! that is out of range is rejected instead of being written and breaking the
//! next start.

use crate::{config::Config, paths, ux::Ui};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Integer,
    Boolean,
    Url,
    Path,
    Choice(&'static [&'static str]),
}

/// One configurable setting, as offered by `nico config set` and the wizard.
#[derive(Clone, Copy, Debug)]
pub struct Setting {
    /// Dotted name used on the command line: `provider`, `dream.enabled`.
    pub name: &'static str,
    /// `None` for a top-level key, `Some("dream")` inside `[dream]`.
    pub section: Option<&'static str>,
    /// The TOML key inside that section.
    pub key: &'static str,
    pub kind: Kind,
    pub help: &'static str,
}

const PROVIDERS: &[&str] = &["deepseek", "openai"];

pub const SETTINGS: &[Setting] = &[
    Setting {
        name: "provider",
        section: None,
        key: "provider",
        kind: Kind::Choice(PROVIDERS),
        help: "model provider: deepseek or openai",
    },
    Setting {
        name: "model",
        section: None,
        key: "model",
        kind: Kind::Text,
        help: "model name for the provider",
    },
    Setting {
        name: "reasoning_effort",
        section: None,
        key: "reasoning_effort",
        kind: Kind::Text,
        help: "OpenAI reasoning effort: low, medium or high",
    },
    Setting {
        name: "timeout_secs",
        section: None,
        key: "timeout_secs",
        kind: Kind::Integer,
        help: "per model call timeout in seconds (5..600)",
    },
    Setting {
        name: "home",
        section: None,
        key: "home",
        kind: Kind::Path,
        help: "runtime state directory",
    },
    Setting {
        name: "workspace",
        section: None,
        key: "workspace",
        kind: Kind::Path,
        help: "workspace directory: memory, identity, skills, sessions",
    },
    Setting {
        name: "sessions",
        section: None,
        key: "sessions",
        kind: Kind::Path,
        help: "conversation records (default: <workspace>/sessions)",
    },
    Setting {
        name: "allow_write",
        section: None,
        key: "allow_write",
        kind: Kind::Boolean,
        help: "legacy v0.3 flag; must be true (or unset) in v0.4.0 — false blocks startup",
    },
    Setting {
        name: "deepseek_base",
        section: None,
        key: "deepseek_base",
        kind: Kind::Url,
        help: "DeepSeek API endpoint",
    },
    Setting {
        name: "openai_base",
        section: None,
        key: "openai_base",
        kind: Kind::Url,
        help: "OpenAI Codex endpoint",
    },
    Setting {
        name: "openai_auth_base",
        section: None,
        key: "openai_auth_base",
        kind: Kind::Url,
        help: "OpenAI OAuth endpoint",
    },
    Setting {
        name: "context.core_token_budget",
        section: Some("context"),
        key: "core_token_budget",
        kind: Kind::Integer,
        help: "tokens reserved for core documents (512..64000)",
    },
    Setting {
        name: "context.document_bytes",
        section: Some("context"),
        key: "document_bytes",
        kind: Kind::Integer,
        help: "bytes loaded from one core document (1024..262144)",
    },
    Setting {
        name: "context.skills_index_bytes",
        section: Some("context"),
        key: "skills_index_bytes",
        kind: Kind::Integer,
        help: "bytes for the skills index, 0 disables it",
    },
    Setting {
        name: "dream.enabled",
        section: Some("dream"),
        key: "enabled",
        kind: Kind::Boolean,
        help: "run Dreaming automatically",
    },
    Setting {
        name: "dream.interval_secs",
        section: Some("dream"),
        key: "interval_secs",
        kind: Kind::Integer,
        help: "seconds between consolidation cycles (60..2592000)",
    },
    Setting {
        name: "dream.idle_secs",
        section: Some("dream"),
        key: "idle_secs",
        kind: Kind::Integer,
        help: "quiet seconds required before a run starts",
    },
    Setting {
        name: "dream.timeout_secs",
        section: Some("dream"),
        key: "timeout_secs",
        kind: Kind::Integer,
        help: "wall clock limit for one run (10..3600)",
    },
    Setting {
        name: "dream.max_model_calls",
        section: Some("dream"),
        key: "max_model_calls",
        kind: Kind::Integer,
        help: "model calls allowed in one run (1..64)",
    },
    Setting {
        name: "dream.max_tool_calls",
        section: Some("dream"),
        key: "max_tool_calls",
        kind: Kind::Integer,
        help: "tool calls allowed in one run (1..512)",
    },
    Setting {
        name: "dream.experience_bytes",
        section: Some("dream"),
        key: "experience_bytes",
        kind: Kind::Integer,
        help: "conversation bytes read per run (1024..65536)",
    },
    Setting {
        name: "dream.provider",
        section: Some("dream"),
        key: "provider",
        kind: Kind::Choice(&["deepseek", "openai"]),
        help: "provider override for Dreaming",
    },
    Setting {
        name: "dream.model",
        section: Some("dream"),
        key: "model",
        kind: Kind::Text,
        help: "model override for Dreaming",
    },
    Setting {
        name: "dream.reasoning_effort",
        section: Some("dream"),
        key: "reasoning_effort",
        kind: Kind::Text,
        help: "reasoning effort override for Dreaming",
    },
];

pub fn find(name: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|setting| setting.name == name)
}

/// Renders one value as a TOML literal after checking its type.
pub fn toml_literal(setting: &Setting, value: &str) -> Result<String> {
    let value = value.trim();
    match setting.kind {
        Kind::Integer => {
            let number: i64 = value
                .parse()
                .with_context(|| format!("{} must be a whole number", setting.name))?;
            Ok(number.to_string())
        }
        Kind::Boolean => match value.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok("true".to_owned()),
            "false" | "0" | "no" | "off" => Ok("false".to_owned()),
            _ => bail!("{} must be true or false", setting.name),
        },
        Kind::Url => {
            let url = reqwest::Url::parse(value)
                .with_context(|| format!("{} must be an absolute http(s) URL", setting.name))?;
            if !matches!(url.scheme(), "http" | "https") {
                bail!("{} must be an http or https URL", setting.name);
            }
            Ok(toml_string(value).to_string())
        }
        Kind::Path => Ok(toml_string(value)),
        Kind::Text => Ok(toml_string(value)),
        Kind::Choice(choices) => {
            let lower = value.to_ascii_lowercase();
            if !choices.contains(&lower.as_str()) {
                bail!("{} must be one of {}", setting.name, choices.join(", "));
            }
            Ok(toml_string(&lower))
        }
    }
}

/// Quotes a string as a TOML basic string.
pub fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// True when the line assigns exactly `key` (not a longer key with a prefix).
fn assigns(line: &str, key: &str) -> bool {
    let trimmed = line.trim_start();
    let Some(rest) = trimmed.strip_prefix(key) else {
        return false;
    };
    rest.trim_start().starts_with('=')
}

/// Sets one key in TOML text, preserving every other line.
pub fn set_in_text(text: &str, section: Option<&str>, key: &str, literal: &str) -> Result<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let entry = format!("{key} = {literal}");

    match section {
        None => {
            // Top-level block: everything before the first `[section]` header.
            let end = lines
                .iter()
                .position(|line| line.trim_start().starts_with('['))
                .unwrap_or(lines.len());
            if let Some(index) = (0..end).find(|&index| assigns(&lines[index], key)) {
                lines[index] = entry;
            } else {
                let insert_at = (0..end)
                    .rev()
                    .find(|&index| !lines[index].trim().is_empty())
                    .map(|index| index + 1)
                    .unwrap_or(0);
                if insert_at == 0 {
                    lines.insert(0, entry);
                } else {
                    lines.insert(insert_at, entry);
                }
            }
        }
        Some(section) => {
            let header = format!("[{section}]");
            let start = lines
                .iter()
                .position(|line| line.trim() == header)
                .map(|index| index + 1);
            match start {
                None => {
                    while lines.last().is_some_and(|line| line.trim().is_empty()) {
                        lines.pop();
                    }
                    if !lines.is_empty() {
                        lines.push(String::new());
                    }
                    lines.push(header);
                    lines.push(entry);
                }
                Some(start) => {
                    let end = (start..lines.len())
                        .find(|&index| lines[index].trim_start().starts_with('['))
                        .unwrap_or(lines.len());
                    if let Some(index) = (start..end).find(|&index| assigns(&lines[index], key)) {
                        lines[index] = entry;
                    } else {
                        let insert_at = (start..end)
                            .rev()
                            .find(|&index| !lines[index].trim().is_empty())
                            .map(|index| index + 1)
                            .unwrap_or(start);
                        lines.insert(insert_at, entry);
                    }
                }
            }
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Ok(out)
}

/// Sets a setting in the configuration file, validating before writing.
///
/// Returns the path written. Unknown keys are rejected so a typo cannot look
/// like a successful change.
pub fn set(setting_name: &str, value: &str) -> Result<PathBuf> {
    let setting = find(setting_name).with_context(|| {
        format!("unknown setting `{setting_name}`; run `nico config` to see the supported keys")
    })?;
    let literal = toml_literal(setting, value)?;
    let path = paths::config_file()?;
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let updated = set_in_text(&existing, setting.section, setting.key, &literal)?;
    // Parse and range-check exactly as the runtime would.
    Config::parse_text(&path, &updated)
        .with_context(|| format!("`{setting_name} = {literal}` was rejected"))?;
    write_config(&path, &updated)?;
    Ok(path)
}

/// Writes the configuration atomically, creating the directory if needed.
pub fn write_config(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    paths::write_atomic(path, text.as_bytes(), false)
}

/// Sets several values in one validated write; used by the setup wizard.
pub fn apply(values: &[(String, String)]) -> Result<PathBuf> {
    let path = paths::config_file()?;
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    for (name, value) in values {
        let setting =
            find(name).with_context(|| format!("unknown setting `{name}` in the setup plan"))?;
        let literal = toml_literal(setting, value)?;
        text = set_in_text(&text, setting.section, setting.key, &literal)?;
    }
    Config::parse_text(&path, &text).context("the new configuration was rejected")?;
    write_config(&path, &text)?;
    Ok(path)
}

/// Reads one setting from the configuration file only (no environment merge).
///
/// The wizard uses this to tell "the operator chose this" from "this is the
/// built-in default", so an existing choice is never silently replaced.
pub fn configured(name: &str) -> Option<String> {
    let setting = find(name)?;
    let text = std::fs::read_to_string(paths::config_file().ok()?).ok()?;
    let data: toml::Value = text.parse().ok()?;
    let value = match setting.section {
        None => data.get(setting.key)?,
        Some(section) => data.get(section)?.get(setting.key)?,
    };
    match value {
        toml::Value::String(text) => Some(text.clone()),
        toml::Value::Integer(number) => Some(number.to_string()),
        toml::Value::Boolean(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Removes a key so the runtime falls back to its default ("inherit").
pub fn unset(name: &str) -> Result<PathBuf> {
    let setting = find(name).with_context(|| format!("unknown setting `{name}`"))?;
    let path = paths::config_file()?;
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let updated = remove_from_text(&existing, setting.section, setting.key);
    Config::parse_text(&path, &updated)
        .with_context(|| format!("removing `{name}` would break the configuration"))?;
    write_config(&path, &updated)?;
    Ok(path)
}

/// Deletes the line that assigns `key`, leaving every other line untouched.
pub fn remove_from_text(text: &str, section: Option<&str>, key: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let range = match section {
        None => {
            let end = lines
                .iter()
                .position(|line| line.trim_start().starts_with('['))
                .unwrap_or(lines.len());
            0..end
        }
        Some(section) => {
            let header = format!("[{section}]");
            match lines.iter().position(|line| line.trim() == header) {
                Some(index) => {
                    let start = index + 1;
                    let end = (start..lines.len())
                        .find(|&index| lines[index].trim_start().starts_with('['))
                        .unwrap_or(lines.len());
                    start..end
                }
                None => 0..0,
            }
        }
    };
    if let Some(index) = range.clone().find(|&index| assigns(&lines[index], key)) {
        lines.remove(index);
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// `nico config`: the effective values and the paths they resolve to.
pub fn show(ui: &Ui) -> Result<()> {
    let config = Config::load()?;
    let exists = config.path.exists();
    ui_line(ui.title("Nico config"));
    ui_line("");
    ui_line(ui.row(
        "File",
        &format!(
            "{}{}",
            config.path.display(),
            if exists { "" } else { " (not created yet)" }
        ),
        12,
    ));
    ui_line(ui.row("State", &config.home.display().to_string(), 12));
    ui_line(ui.row("Workspace", &config.workspace.display().to_string(), 12));
    ui_line(ui.row("Sessions", &config.sessions.display().to_string(), 12));
    ui_line("");
    ui_line(ui.row(
        "Provider",
        &format!("{} ({})", config.provider, config.model),
        12,
    ));
    ui_line(ui.row("Effort", &config.effort, 12));
    ui_line(ui.row("Timeout", &format!("{} s", config.timeout), 12));
    ui_line(ui.row(
        "Permissions",
        if config.allow_write {
            "OS-account trust boundary (bash/read/write/edit)"
        } else {
            "blocked (legacy allow_write = false; confirm v0.4.0 model)"
        },
        12,
    ));
    ui_line("");
    ui_line(ui.row(
        "Context",
        &format!(
            "{} tokens · {} bytes/doc · {} bytes skills",
            config.context.core_token_budget,
            config.context.document_bytes,
            config.context.skills_index_bytes
        ),
        12,
    ));
    ui_line(ui.row(
        "Dreaming",
        &format!(
            "{} · every {} s · idle {} s · {} model / {} tool calls",
            if config.dream.enabled {
                "enabled"
            } else {
                "disabled"
            },
            config.dream.interval_secs,
            config.dream.idle_secs,
            config.dream.max_model_calls,
            config.dream.max_tool_calls
        ),
        12,
    ));
    let dream_model = config
        .dream
        .model
        .clone()
        .or_else(|| config.dream.provider.as_ref().map(|_| config.model.clone()));
    if let Some(model) = dream_model {
        ui_line(ui.row("Dream model", &model, 12));
    }
    ui_line("");
    ui_line(format!(
        "  {}",
        ui.dim("Environment variables override these values; secrets are never stored here.")
    ));
    Ok(())
}

fn ui_line(text: impl std::fmt::Display) {
    crate::ux::line(text);
}

/// `nico config edit`: hands the file to the user's editor.
pub fn edit() -> Result<()> {
    let path = paths::config_file()?;
    if !path.exists() {
        write_config(&path, "")?;
    }
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .ok()
        .filter(|value| !value.trim().is_empty())
        .context("no editor configured: set $EDITOR (for example `export EDITOR=vim`)")?;
    let mut parts = editor.split_whitespace();
    let program = parts.next().context("$EDITOR is empty")?;
    let status = std::process::Command::new(program)
        .args(parts)
        .arg(&path)
        .status()
        .with_context(|| format!("cannot run {program}"))?;
    if !status.success() {
        bail!("the editor exited with {status}");
    }
    // Reject a broken file immediately instead of at the next start.
    Config::load().context("the edited configuration is not usable")?;
    crate::ux::line("configuration is valid");
    Ok(())
}

/// Prints the effective value of one setting.
pub fn get(name: &str) -> Result<()> {
    let config = Config::load()?;
    let value = match name {
        "provider" => config.provider.clone(),
        "model" => config.model.clone(),
        "reasoning_effort" => config.effort.clone(),
        "timeout_secs" => config.timeout.to_string(),
        "home" => config.home.display().to_string(),
        "workspace" => config.workspace.display().to_string(),
        "sessions" => config.sessions.display().to_string(),
        "allow_write" => config.allow_write.to_string(),
        "deepseek_base" => config.deepseek_base.clone(),
        "openai_base" => config.openai_base.clone(),
        "openai_auth_base" => config.openai_auth_base.clone(),
        "context.core_token_budget" => config.context.core_token_budget.to_string(),
        "context.document_bytes" => config.context.document_bytes.to_string(),
        "context.skills_index_bytes" => config.context.skills_index_bytes.to_string(),
        "dream.enabled" => config.dream.enabled.to_string(),
        "dream.interval_secs" => config.dream.interval_secs.to_string(),
        "dream.idle_secs" => config.dream.idle_secs.to_string(),
        "dream.timeout_secs" => config.dream.run_timeout_secs.to_string(),
        "dream.max_model_calls" => config.dream.max_model_calls.to_string(),
        "dream.max_tool_calls" => config.dream.max_tool_calls.to_string(),
        "dream.experience_bytes" => config.dream.experience_bytes.to_string(),
        "dream.provider" => config.dream.provider.clone().unwrap_or_default(),
        "dream.model" => config.dream.model.clone().unwrap_or_default(),
        "dream.reasoning_effort" => config.dream.effort.clone().unwrap_or_default(),
        other => bail!("unknown setting `{other}`"),
    };
    crate::ux::line(value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_existing_value_is_replaced_in_place() {
        let text = "# my config\nprovider = \"deepseek\"\nmodel = \"deepseek-chat\"\n";
        let out = set_in_text(text, None, "provider", "\"openai\"").unwrap();
        assert!(out.starts_with("# my config"));
        assert!(out.contains("provider = \"openai\""));
        assert!(out.contains("model = \"deepseek-chat\""));
        assert_eq!(out.matches("provider").count(), 1);
    }

    #[test]
    fn a_missing_top_level_key_is_added_before_the_first_section() {
        let text = "# comment\nprovider = \"deepseek\"\n\n[dream]\nenabled = true\n";
        let out = set_in_text(text, None, "model", "\"m\"").unwrap();
        let model_line = out.find("model = \"m\"").unwrap();
        let section = out.find("[dream]").unwrap();
        assert!(model_line < section, "{out}");
        assert!(out.starts_with("# comment"));
    }

    #[test]
    fn a_sectioned_key_is_set_inside_its_section_only() {
        let text = "provider = \"deepseek\"\n\n[dream]\nenabled = true\n\n[context]\ncore_token_budget = 6000\n";
        let out = set_in_text(text, Some("context"), "core_token_budget", "7000").unwrap();
        assert!(out.contains("[context]\ncore_token_budget = 7000"));
        assert!(out.contains("[dream]\nenabled = true"));
        // The same key name in another section is untouched.
        let out = set_in_text(&out, Some("dream"), "enabled", "false").unwrap();
        assert!(out.contains("[dream]\nenabled = false"));
        assert!(out.contains("[context]\ncore_token_budget = 7000"));
    }

    #[test]
    fn a_new_section_is_appended() {
        let text = "provider = \"deepseek\"\n";
        let out = set_in_text(text, Some("dream"), "enabled", "false").unwrap();
        assert!(out.contains("\n[dream]\nenabled = false\n"), "{out}");
    }

    #[test]
    fn prefix_keys_are_not_confused() {
        let text = "model = \"a\"\ndream_model = \"b\"\n";
        let out = set_in_text(text, None, "model", "\"c\"").unwrap();
        assert!(out.contains("model = \"c\""));
        assert!(out.contains("dream_model = \"b\""));
    }

    #[test]
    fn literals_are_typed_and_quoted() {
        let provider = find("provider").unwrap();
        assert_eq!(toml_literal(provider, "OpenAI").unwrap(), "\"openai\"");
        assert!(toml_literal(provider, "claude").is_err());
        let enabled = find("dream.enabled").unwrap();
        assert_eq!(toml_literal(enabled, "yes").unwrap(), "true");
        assert!(toml_literal(enabled, "maybe").is_err());
        let interval = find("dream.interval_secs").unwrap();
        assert_eq!(toml_literal(interval, " 7200 ").unwrap(), "7200");
        assert!(toml_literal(interval, "soon").is_err());
        let model = find("model").unwrap();
        assert_eq!(toml_literal(model, "a\"b").unwrap(), "\"a\\\"b\"");
    }

    #[test]
    fn a_key_can_be_removed_to_restore_the_default() {
        let text = "[dream]\nenabled = true\nprovider = \"openai\"\n\n[context]\ncore_token_budget = 6000\n";
        let out = remove_from_text(text, Some("dream"), "provider");
        assert!(!out.contains("provider"));
        assert!(out.contains("enabled = true"));
        assert!(out.contains("[context]"));
        // Removing the same key twice is harmless.
        let again = remove_from_text(&out, Some("dream"), "provider");
        assert_eq!(again, out);
    }

    #[test]
    fn every_setting_has_a_unique_name() {
        for (index, setting) in SETTINGS.iter().enumerate() {
            assert!(
                !SETTINGS[..index]
                    .iter()
                    .any(|other| other.name == setting.name),
                "duplicate setting {}",
                setting.name
            );
            assert!(find(setting.name).is_some());
        }
    }
}
