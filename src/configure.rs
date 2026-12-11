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

use crate::{
    config::{self, Config},
    i18n::{t, tr},
    paths,
    release_source::{self, Source},
    ux::Ui,
};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Integer,
    Float,
    Boolean,
    Url,
    Path,
    Choice(&'static [&'static str]),
    /// An interface language code; stored in its canonical case (`zh-CN`).
    Language,
    /// `"auto"` or a positive integer token count.
    WindowTokens,
    /// A reasoning effort: `auto` or a provider-defined level (syntax checked only).
    Effort,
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
        name: "language",
        section: None,
        key: "language",
        kind: Kind::Language,
        help: "interface language: en, zh-CN, zh-TW or ja",
    },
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
        kind: Kind::Effort,
        help: "reasoning effort: auto (model default) or a level the model supports",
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
        name: "web.enabled",
        section: Some("web"),
        key: "enabled",
        kind: Kind::Boolean,
        help: "web.help",
    },
    Setting {
        name: "web.provider",
        section: Some("web"),
        key: "provider",
        kind: Kind::Choice(&["deepseek"]),
        help: "web.help",
    },
    Setting {
        name: "context.window_tokens",
        section: Some("context"),
        key: "window_tokens",
        kind: Kind::WindowTokens,
        help: "model context window in tokens, or \"auto\"",
    },
    Setting {
        name: "models.cache_ttl_secs",
        section: Some("models"),
        key: "cache_ttl_secs",
        kind: Kind::Integer,
        help: "model catalog cache refresh interval in seconds (300..604800, default 86400)",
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
        name: "context.compaction.enabled",
        section: Some("context.compaction"),
        key: "enabled",
        kind: Kind::Boolean,
        help: "enable automatic context compaction",
    },
    Setting {
        name: "context.compaction.threshold",
        section: Some("context.compaction"),
        key: "threshold",
        kind: Kind::Float,
        help: "context ratio triggering compaction (0.30..0.95)",
    },
    Setting {
        name: "context.compaction.target_ratio",
        section: Some("context.compaction"),
        key: "target_ratio",
        kind: Kind::Float,
        help: "target context ratio after compaction (0.10..0.70)",
    },
    Setting {
        name: "context.compaction.provider",
        section: Some("context.compaction"),
        key: "provider",
        kind: Kind::Choice(&["deepseek", "openai"]),
        help: "provider override for context compaction",
    },
    Setting {
        name: "context.compaction.model",
        section: Some("context.compaction"),
        key: "model",
        kind: Kind::Text,
        help: "model override for context compaction",
    },
    Setting {
        name: "context.compaction.reasoning_effort",
        section: Some("context.compaction"),
        key: "reasoning_effort",
        kind: Kind::Effort,
        help: "reasoning effort override for context compaction",
    },
    Setting {
        name: "dream.enabled",
        section: Some("dream"),
        key: "enabled",
        kind: Kind::Boolean,
        help: "run Dreaming automatically",
    },
    Setting {
        name: "dream.schedule",
        section: Some("dream"),
        key: "schedule",
        kind: Kind::Text,
        help: "daily rotation & Dreaming time in HH:MM (default 04:00)",
    },
    Setting {
        name: "dream.timezone",
        section: Some("dream"),
        key: "timezone",
        kind: Kind::Text,
        help: "timezone for daily schedule: \"local\" or IANA name (e.g. Asia/Shanghai)",
    },
    Setting {
        name: "dream.idle_secs",
        section: Some("dream"),
        key: "idle_secs",
        kind: Kind::Integer,
        help: "quiet seconds required before a scheduled run starts",
    },
    Setting {
        name: "dream.experience_page_bytes",
        section: Some("dream"),
        key: "experience_page_bytes",
        kind: Kind::Integer,
        help: "page size in bytes when Dreaming streams unprocessed experience (4096..262144)",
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
        kind: Kind::Effort,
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
                .with_context(|| tr("config.err.integer", &[("name", &setting.name)]))?;
            Ok(number.to_string())
        }
        Kind::Float => {
            let number: f64 = value
                .parse()
                .with_context(|| tr("config.err.float", &[("name", &setting.name)]))?;
            if !number.is_finite() {
                bail!("{}", tr("config.err.float", &[("name", &setting.name)]));
            }
            let rendered = format!("{number}");
            if rendered.contains('.') {
                Ok(rendered)
            } else {
                Ok(format!("{rendered}.0"))
            }
        }
        Kind::WindowTokens => {
            if value.eq_ignore_ascii_case("auto") {
                Ok(toml_string("auto"))
            } else {
                let number: i64 = value
                    .parse()
                    .with_context(|| t("config.err.window_tokens"))?;
                Ok(number.to_string())
            }
        }
        Kind::Boolean => match value.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok("true".to_owned()),
            "false" | "0" | "no" | "off" => Ok("false".to_owned()),
            _ => bail!("{}", tr("config.err.boolean", &[("name", &setting.name)])),
        },
        Kind::Url => {
            let url = reqwest::Url::parse(value)
                .with_context(|| tr("config.err.url", &[("name", &setting.name)]))?;
            if !matches!(url.scheme(), "http" | "https") {
                bail!(
                    "{}",
                    tr("config.err.url_scheme", &[("name", &setting.name)])
                );
            }
            Ok(toml_string(value).to_string())
        }
        Kind::Path => Ok(toml_string(value)),
        Kind::Text => Ok(toml_string(value)),
        Kind::Effort => Ok(toml_string(&crate::effort::validate_syntax(value)?)),
        Kind::Language => match crate::i18n::Lang::parse(value) {
            Some(lang) => Ok(toml_string(lang.code())),
            None => bail!(
                "{}",
                crate::i18n::tr(
                    "config.language_invalid",
                    &[("value", &value), ("supported", &crate::i18n::supported())]
                )
            ),
        },
        Kind::Choice(choices) => {
            let lower = value.to_ascii_lowercase();
            if !choices.contains(&lower.as_str()) {
                bail!(
                    "{}",
                    tr(
                        "config.err.choice",
                        &[("name", &setting.name), ("choices", &choices.join(", "))]
                    )
                );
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
    let _lock = ConfigLock::acquire()?;
    set_unlocked(setting_name, value)
}

fn set_unlocked(setting_name: &str, value: &str) -> Result<PathBuf> {
    if let Some(source) = Source::from_key(setting_name) {
        return edit_release_sources_unlocked(&[(source, Some(value))]);
    }
    if setting_name == "skills.extra_dirs" {
        return edit_skills_extra_dirs(Some(value));
    }
    let setting =
        find(setting_name).with_context(|| tr("config.err.unknown", &[("name", &setting_name)]))?;
    let literal = toml_literal(setting, value)?;
    let path = paths::config_file()?;
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let updated = set_in_text(&existing, setting.section, setting.key, &literal)?;
    if setting_name == "language" && !existing.trim().is_empty() {
        // Changing the interface language must work even when another setting
        // in the file is incomplete (so the operator can switch language to
        // read `nico doctor`). Syntax errors in the file itself still refuse.
        updated
            .parse::<toml::Value>()
            .with_context(|| tr("config.err.invalid_toml", &[("path", &path.display())]))?;
        write_config(&path, &updated)?;
        return Ok(path);
    }
    // Parse and range-check exactly as the runtime would.
    Config::parse_text(&path, &updated).with_context(|| {
        tr(
            "config.err.rejected",
            &[("name", &setting_name), ("literal", &literal)],
        )
    })?;
    write_config(&path, &updated)?;
    Ok(path)
}

/// Writes the configuration atomically, creating the directory if needed.
pub fn write_config(path: &Path, text: &str) -> Result<()> {
    paths::write_atomic(path, text.as_bytes(), false)
}

/// Serializes configuration read-modify-write cycles across processes and threads.
///
/// A change is read, edited, validated, then written. The CLI, the setup wizard and
/// a running receiver answering `/model` can otherwise read the same revision and
/// the later writer would silently drop the other change. The guard is a small
/// `.lock` file next to the configuration, created `0600` and released when
/// dropped (or by the OS if the process exits); it is never read as configuration.
struct ConfigLock(std::fs::File);

impl ConfigLock {
    fn acquire() -> Result<Self> {
        use fs2::FileExt as _;
        let config = paths::config_file()?;
        let name = config
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "config.toml".to_owned());
        let path = config.with_file_name(format!("{name}.lock"));
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)
                .with_context(|| tr("common.err.cannot_create", &[("path", &dir.display())]))?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let file = options.open(&path).with_context(|| {
            tr(
                "config.err.lock",
                &[("path", &path.display()), ("error", &"cannot open")],
            )
        })?;
        if let Err(error) = file.lock_exclusive() {
            bail!(
                "{}",
                tr(
                    "config.err.lock",
                    &[("path", &path.display()), ("error", &error)]
                )
            );
        }
        Ok(Self(file))
    }
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

/// Sets several values in one validated write; used by the setup wizard.
pub fn apply(values: &[(String, String)]) -> Result<PathBuf> {
    let edits: Vec<(&str, Option<String>)> = values
        .iter()
        .map(|(name, value)| (name.as_str(), Some(value.clone())))
        .collect();
    apply_edits(&edits)
}

/// Applies a batch of set (`Some`) and remove (`None`) edits in one validated write.
///
/// `nico model set` changes provider, model and effort as a single change: the new
/// text is parsed and range-checked exactly as the runtime would before it is
/// written once, so a selection can never be left half-applied. `None` removes a
/// key, which is how "inherit" is expressed for Dreaming and Compaction.
pub fn apply_edits(edits: &[(&str, Option<String>)]) -> Result<PathBuf> {
    let _lock = ConfigLock::acquire()?;
    apply_edits_unlocked(edits)
}

fn apply_edits_unlocked(edits: &[(&str, Option<String>)]) -> Result<PathBuf> {
    let path = paths::config_file()?;
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    for (name, value) in edits {
        let setting =
            find(name).with_context(|| tr("config.err.unknown_plan", &[("name", &name)]))?;
        text = match value {
            Some(value) => {
                let literal = toml_literal(setting, value)?;
                set_in_text(&text, setting.section, setting.key, &literal)?
            }
            None => remove_from_text(&text, setting.section, setting.key),
        };
    }
    Config::parse_text(&path, &text).with_context(|| t("config.err.plan_rejected"))?;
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
        Some(section) => {
            let mut cur = &data;
            for part in section.split('.') {
                cur = cur.get(part)?;
            }
            cur.get(setting.key)?
        }
    };
    match value {
        toml::Value::String(text) => Some(text.clone()),
        toml::Value::Integer(number) => Some(number.to_string()),
        toml::Value::Float(number) => Some(number.to_string()),
        toml::Value::Boolean(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Removes a key so the runtime falls back to its default ("inherit").
pub fn unset(name: &str) -> Result<PathBuf> {
    let _lock = ConfigLock::acquire()?;
    unset_unlocked(name)
}

fn unset_unlocked(name: &str) -> Result<PathBuf> {
    if let Some(source) = Source::from_key(name) {
        return edit_release_sources_unlocked(&[(source, None)]);
    }
    if name == "skills.extra_dirs" {
        return edit_skills_extra_dirs(None);
    }
    // Also allow cleanly unsetting deprecated v0.5 keys to tidy up migrated configs.
    let (section, key) = if let Some(setting) = find(name) {
        (setting.section, setting.key)
    } else if let Some(legacy_key) = name.strip_prefix("dream.").filter(|k| {
        matches!(
            *k,
            "interval_secs"
                | "timeout_secs"
                | "max_model_calls"
                | "max_tool_calls"
                | "experience_bytes"
        )
    }) {
        (Some("dream"), legacy_key)
    } else {
        bail!("{}", tr("config.err.unknown_short", &[("name", &name)]));
    };
    let path = paths::config_file()?;
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let updated = remove_from_text(&existing, section, key);
    Config::parse_text(&path, &updated)
        .with_context(|| tr("config.err.unset_breaks", &[("name", &name)]))?;
    write_config(&path, &updated)?;
    Ok(path)
}

/// Use a structural edit for release settings: quoted keys, dotted keys and
/// inline tables are valid TOML, and should be removable as well as readable.
/// Validate only the edited endpoints, not unrelated model settings or overrides.
pub(crate) fn edit_release_sources(edits: &[(Source, Option<&str>)]) -> Result<PathBuf> {
    let _lock = ConfigLock::acquire()?;
    edit_release_sources_unlocked(edits)
}

fn edit_release_sources_unlocked(edits: &[(Source, Option<&str>)]) -> Result<PathBuf> {
    let path = paths::config_file()?;
    let original = config::read_text(&path)?;
    let mut doc = original
        .parse::<toml_edit::DocumentMut>()
        .with_context(|| tr("config.err.invalid_toml", &[("path", &path.display())]))?;
    for &(source, value) in edits {
        let value = value
            .map(|value| release_source::base_url(value, source.key()))
            .transpose()?;
        let update = match doc.get_mut("update") {
            Some(update) => update,
            None if value.is_none() => continue,
            None => doc
                .entry("update")
                .or_insert(toml_edit::Item::Table(toml_edit::Table::new())),
        };
        let update = update
            .as_table_like_mut()
            .with_context(|| t("config.err.update_table"))?;
        if let Some(value) = value {
            let value = source.display_base(Some(&value));
            if let Some(entry) = update
                .get_mut(source.field())
                .and_then(toml_edit::Item::as_value_mut)
            {
                let mut replacement = toml_edit::Value::from(value);
                *replacement.decor_mut() = entry.decor().clone();
                *entry = replacement;
            } else {
                update.insert(source.field(), toml_edit::value(value));
            }
        } else {
            update.remove(source.field());
        }
    }
    let updated = doc.to_string();
    if updated != original {
        write_config(&path, &updated)?;
    }
    Ok(path)
}

pub(crate) fn edit_skills_extra_dirs(value: Option<&str>) -> Result<PathBuf> {
    let path = paths::config_file()?;
    let original = config::read_text(&path)?;
    let mut doc = original
        .parse::<toml_edit::DocumentMut>()
        .with_context(|| tr("config.err.invalid_toml", &[("path", &path.display())]))?;
    match value {
        Some(raw) => {
            let mut arr = toml_edit::Array::new();
            for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                arr.push(item);
            }
            let skills = doc
                .entry("skills")
                .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
            let table = skills
                .as_table_like_mut()
                .with_context(|| t("skills.config_table"))?;
            table.insert("extra_dirs", toml_edit::value(arr));
        }
        None => {
            if let Some(table) = doc
                .get_mut("skills")
                .and_then(toml_edit::Item::as_table_like_mut)
            {
                table.remove("extra_dirs");
            }
        }
    }
    let updated = doc.to_string();
    Config::parse_text(&path, &updated)?;
    if updated != original {
        write_config(&path, &updated)?;
    }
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
    let (path, data) = config::load_document()?;
    let config = Config::from_document(&path, &data)?;
    let exists = path.exists();
    let api_url = Source::Api.display_base(Source::Api.resolve(None, &data)?.as_ref());
    let download_url =
        Source::Download.display_base(Source::Download.resolve(None, &data)?.as_ref());
    let col = [
        t("config.row.file"),
        t("config.row.state"),
        t("config.row.workspace"),
        t("config.row.sessions"),
        t("config.row.language"),
        t("config.row.provider"),
        t("config.row.effort"),
        t("config.row.timeout"),
        t("config.row.permissions"),
        t("config.row.context"),
        t("config.row.compaction"),
        t("config.row.compaction_model"),
        t("config.row.compaction_effort"),
        t("web.label"),
        t("config.row.dreaming"),
        t("config.row.dream_model"),
        t("config.row.dream_effort"),
        t("config.row.release_api"),
        t("config.row.release_download"),
    ]
    .iter()
    .map(|text| crate::ux::display_width(text))
    .chain(
        (!config.skills.extra_dirs.is_empty())
            .then(|| crate::ux::display_width(&t("config.row.skills_extra_dirs"))),
    )
    .max()
    .unwrap_or(12);
    let row = |label: &str, value: &str| ui.row(label, value, col);
    ui_line(ui.title(&t("config.title")));
    ui_line("");
    ui_line(row(
        &t("config.row.file"),
        &format!(
            "{}{}",
            config.path.display(),
            if exists {
                String::new()
            } else {
                t("config.not_created")
            }
        ),
    ));
    ui_line(row(
        &t("config.row.state"),
        &config.home.display().to_string(),
    ));
    ui_line(row(
        &t("config.row.workspace"),
        &config.workspace.display().to_string(),
    ));
    ui_line(row(
        &t("config.row.sessions"),
        &config.sessions.display().to_string(),
    ));
    ui_line(row(
        &t("config.row.language"),
        &format!(
            "{} ({})",
            config.language.native_name(),
            config.language.code()
        ),
    ));
    ui_line("");
    ui_line(row(
        &t("config.row.provider"),
        &format!("{} ({})", config.provider, config.model),
    ));
    let settings = crate::agent::Settings::from_config(&config);
    // The effort row shows what the model will actually do, not only the stored value:
    // `auto` reports the provider's default and an unsupported level says it is not sent.
    ui_line(row(
        &t("config.row.effort"),
        &crate::modelctl::state(&settings, crate::modelctl::Role::Awake).effort_text(),
    ));
    ui_line(row(
        &t("config.row.timeout"),
        &tr("config.seconds", &[("n", &config.timeout)]),
    ));
    ui_line(row(
        &t("config.row.permissions"),
        &if config.allow_write {
            t("config.permissions.trust")
        } else {
            t("config.permissions.blocked")
        },
    ));
    ui_line("");
    let caps = crate::models::resolve_capabilities_offline(
        &settings,
        &config.provider,
        &config.model,
        true,
        crate::runtime::now_ms(),
    );
    let window_label = match config.context.window_tokens {
        Some(n) => format!("{n} ({})", caps.window_source.as_str()),
        None => format!(
            "auto ({}, {})",
            caps.context_window_tokens,
            caps.window_source.as_str()
        ),
    };
    ui_line(row(
        &t("config.row.context"),
        &tr(
            "config.context_value",
            &[
                ("window", &window_label),
                ("tokens", &config.context.core_token_budget),
                ("doc", &config.context.document_bytes),
                ("skills", &config.context.skills_index_bytes),
            ],
        ),
    ));
    let comp_state = if config.context.compaction.enabled {
        t("common.enabled")
    } else {
        t("common.disabled")
    };
    let threshold_pct = (config.context.compaction.threshold * 100.0).round() as u32;
    let target_pct = (config.context.compaction.target_ratio * 100.0).round() as u32;
    ui_line(row(
        &t("config.row.compaction"),
        &tr(
            "config.compaction_value",
            &[
                ("state", &comp_state),
                ("threshold", &threshold_pct),
                ("target", &target_pct),
            ],
        ),
    ));
    if config.context.compaction.provider.is_some() || config.context.compaction.model.is_some() {
        let comp_prov = config
            .context
            .compaction
            .provider
            .as_deref()
            .unwrap_or(&config.provider);
        let comp_model = config
            .context
            .compaction
            .model
            .as_deref()
            .unwrap_or(&config.model);
        ui_line(row(
            &t("config.row.compaction_model"),
            &format!("{comp_prov} ({comp_model})"),
        ));
        ui_line(row(
            &t("config.row.compaction_effort"),
            &crate::modelctl::state(&settings, crate::modelctl::Role::Compaction).effort_text(),
        ));
    }
    ui_line(row(
        &t("config.row.dreaming"),
        &tr(
            "config.dreaming_value",
            &[
                (
                    "state",
                    &if config.dream.enabled {
                        t("common.enabled")
                    } else {
                        t("common.disabled")
                    },
                ),
                ("schedule", &config.dream.schedule),
                ("timezone", &config.dream.timezone),
                ("idle", &config.dream.idle_secs),
                ("page", &config.dream.experience_page_bytes),
            ],
        ),
    ));
    ui_line(row(
        &t("web.label"),
        &t(crate::status::WebView::detect(config.web_enabled).detail_key()),
    ));
    let dream_model = config
        .dream
        .model
        .clone()
        .or_else(|| config.dream.provider.as_ref().map(|_| config.model.clone()));
    if let Some(model) = dream_model {
        ui_line(row(&t("config.row.dream_model"), &model));
        // The effort is shown next to every independent model, even when it is
        // inherited: "inherits Awake" is a fact the operator needs, not a blank.
        ui_line(row(
            &t("config.row.dream_effort"),
            &crate::modelctl::state(&settings, crate::modelctl::Role::Dreaming).effort_text(),
        ));
    }
    // A file value overridden by the environment is not what runs; say so instead
    // of letting the rows above imply otherwise.
    let mut overridden: Vec<&str> = crate::modelctl::Role::ALL
        .into_iter()
        .flat_map(|role| crate::modelctl::state(&settings, role).env_overrides())
        .collect();
    overridden.sort_unstable();
    overridden.dedup();
    if !overridden.is_empty() {
        ui_line(row(
            &t("config.row.env_override"),
            &tr("config.env_override", &[("vars", &overridden.join(", "))]),
        ));
    }
    if !config.skills.extra_dirs.is_empty() {
        let joined = config
            .skills
            .extra_dirs
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        ui_line(row(&t("config.row.skills_extra_dirs"), &joined));
    }
    ui_line("");
    ui_line(row(&t("config.row.release_api"), &api_url));
    ui_line(row(&t("config.row.release_download"), &download_url));
    ui_line("");
    ui_line(format!("  {}", ui.dim(&t("config.footer"))));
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
        .with_context(|| t("config.no_editor"))?;
    let mut parts = editor.split_whitespace();
    let program = parts.next().with_context(|| t("config.editor_empty"))?;
    let status = std::process::Command::new(program)
        .args(parts)
        .arg(&path)
        .status()
        .with_context(|| tr("config.editor_run", &[("program", &program)]))?;
    if !status.success() {
        bail!("{}", tr("config.editor_exit", &[("status", &status)]));
    }
    // Reject a broken file immediately instead of at the next start.
    Config::load().with_context(|| t("config.edited_invalid"))?;
    crate::ux::line(t("config.valid"));
    Ok(())
}

/// Prints the effective value of one setting.
pub fn get(name: &str) -> Result<()> {
    if let Some(source) = Source::from_key(name) {
        crate::ux::line(source.effective()?);
        return Ok(());
    }
    if name == "language" {
        // Readable even when another setting is incomplete; rejects corrupt TOML
        // and invalid language values instead of letting NICO_LANG mask them.
        let path = paths::config_file()?;
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.into()),
        };
        return match crate::i18n::read_configured_language(&text) {
            Ok(lang) => {
                crate::ux::line(lang.unwrap_or(crate::i18n::Lang::En).code());
                Ok(())
            }
            Err(bad) => bail!(
                "{}",
                tr(
                    "config.language_stored_invalid",
                    &[("value", &bad), ("supported", &crate::i18n::supported())]
                )
            ),
        };
    }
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
        "context.window_tokens" => config
            .context
            .window_tokens
            .map(|n| n.to_string())
            .unwrap_or_else(|| "auto".to_owned()),
        "context.core_token_budget" => config.context.core_token_budget.to_string(),
        "context.document_bytes" => config.context.document_bytes.to_string(),
        "context.skills_index_bytes" => config.context.skills_index_bytes.to_string(),
        "context.compaction.enabled" => config.context.compaction.enabled.to_string(),
        "context.compaction.threshold" => format!("{}", config.context.compaction.threshold),
        "context.compaction.target_ratio" => format!("{}", config.context.compaction.target_ratio),
        "context.compaction.provider" => config
            .context
            .compaction
            .provider
            .clone()
            .unwrap_or_default(),
        "context.compaction.model" => config.context.compaction.model.clone().unwrap_or_default(),
        "context.compaction.reasoning_effort" => {
            config.context.compaction.effort.clone().unwrap_or_default()
        }
        "web.enabled" => config.web_enabled.to_string(),
        "web.provider" => "deepseek".to_owned(),
        "dream.enabled" => config.dream.enabled.to_string(),
        "dream.schedule" => config.dream.schedule.clone(),
        "dream.timezone" => config.dream.timezone.clone(),
        "dream.idle_secs" => config.dream.idle_secs.to_string(),
        "dream.experience_page_bytes" => config.dream.experience_page_bytes.to_string(),
        "dream.provider" => config.dream.provider.clone().unwrap_or_default(),
        "dream.model" => config.dream.model.clone().unwrap_or_default(),
        "dream.reasoning_effort" => config.dream.effort.clone().unwrap_or_default(),
        "skills.extra_dirs" => config
            .skills
            .extra_dirs
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", "),
        other => bail!("{}", tr("config.err.unknown_short", &[("name", &other)])),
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
        let idle = find("dream.idle_secs").unwrap();
        assert_eq!(toml_literal(idle, " 300 ").unwrap(), "300");
        assert!(toml_literal(idle, "soon").is_err());
        let threshold = find("context.compaction.threshold").unwrap();
        assert_eq!(toml_literal(threshold, "0.75").unwrap(), "0.75");
        assert!(toml_literal(threshold, "bad").is_err());
        let win = find("context.window_tokens").unwrap();
        assert_eq!(toml_literal(win, "auto").unwrap(), "\"auto\"");
        assert_eq!(toml_literal(win, "128000").unwrap(), "128000");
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
