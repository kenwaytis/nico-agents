use crate::i18n::{t, tr};
use anyhow::{Context, Result, bail};
use std::{env, path::PathBuf};

pub const DEFAULT_DEEPSEEK_BASE: &str = "https://api.deepseek.com";
pub const DEFAULT_OPENAI_BASE: &str = "https://chatgpt.com/backend-api";
pub const DEFAULT_OPENAI_AUTH_BASE: &str = "https://auth.openai.com";

/// Limits applied to the documents that are loaded into every model call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextConfig {
    /// Budget for core documents, in estimated tokens.
    pub core_token_budget: usize,
    /// Maximum bytes loaded from a single core document.
    pub document_bytes: usize,
    /// Maximum bytes used by the skills index (0 disables it).
    pub skills_index_bytes: usize,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self {
            core_token_budget: 6000,
            document_bytes: 12288,
            skills_index_bytes: 4000,
        }
    }
}

/// Configuration for optional external skill sources.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillsConfig {
    /// Additional external read-only skill directories (never scanned by default).
    pub extra_dirs: Vec<PathBuf>,
}

/// Configuration of the Dreaming mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DreamConfig {
    pub enabled: bool,
    pub interval_secs: u64,
    pub idle_secs: u64,
    /// Optional model override; unset fields inherit the Awake configuration.
    pub provider: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub max_model_calls: u32,
    pub max_tool_calls: u32,
    pub run_timeout_secs: u64,
    pub experience_bytes: usize,
}

impl Default for DreamConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_secs: 86_400,
            idle_secs: 300,
            provider: None,
            model: None,
            effort: None,
            max_model_calls: 16,
            max_tool_calls: 80,
            run_timeout_secs: 300,
            experience_bytes: 65_536,
        }
    }
}

pub struct Config {
    /// Interface language persisted in the file. The environment never
    /// overrides this field: `NICO_LANG`/`--lang` choose the *effective*
    /// language (see `i18n::resolve`), so an invalid stored value is always
    /// reported instead of being masked.
    pub language: crate::i18n::Lang,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub timeout: u64,
    /// The file this configuration was read from (it may not exist).
    pub path: PathBuf,
    /// Runtime state: session store, locks, Dreaming bookkeeping.
    pub home: PathBuf,
    /// The workspace: persistent documents, identity, memory and skills.
    pub workspace: PathBuf,
    /// Append-only conversation records; exposed read-only as `sessions/`.
    pub sessions: PathBuf,
    pub deepseek_base: String,
    pub openai_base: String,
    pub openai_auth_base: String,
    pub allow_write: bool,
    pub context: ContextConfig,
    pub dream: DreamConfig,
    pub skills: SkillsConfig,
    pub web_enabled: bool,
}

pub fn endpoint(value: Option<String>, default: &str) -> Result<String> {
    let value = value.unwrap_or_else(|| default.to_owned());
    let url = reqwest::Url::parse(&value).with_context(|| t("config.err.endpoint_parse"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("{}", t("config.err.endpoint_url"));
    }
    Ok(value.trim_end_matches('/').to_owned())
}

/// Reads one flat configuration value, letting the environment take precedence.
struct Reader<'a> {
    table: Option<&'a toml::Value>,
}

impl<'a> Reader<'a> {
    fn new(table: Option<&'a toml::Value>) -> Self {
        Self { table }
    }
    fn section(&self, name: &str) -> Reader<'a> {
        Reader::new(self.table.and_then(|t| t.get(name)))
    }
    fn text(&self, env_name: &str, field: &str) -> Option<String> {
        env::var(env_name).ok().or_else(|| {
            self.table
                .and_then(|t| t.get(field))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })
    }
    fn integer(&self, env_name: &str, field: &str) -> Result<Option<i64>> {
        if let Ok(value) = env::var(env_name) {
            return Ok(Some(value.trim().parse().with_context(|| {
                tr("config.err.env_int", &[("name", &env_name)])
            })?));
        }
        match self.table.and_then(|t| t.get(field)) {
            None => Ok(None),
            Some(value) => value
                .as_integer()
                .map(Some)
                .with_context(|| tr("config.err.field_int", &[("field", &field)])),
        }
    }
    fn boolean(&self, env_name: &str, field: &str) -> Result<Option<bool>> {
        if let Ok(value) = env::var(env_name) {
            return match value.trim() {
                "1" | "true" | "yes" | "on" => Ok(Some(true)),
                "0" | "false" | "no" | "off" => Ok(Some(false)),
                other => bail!(
                    "{}",
                    tr(
                        "config.err.env_bool",
                        &[("name", &env_name), ("value", &other)]
                    )
                ),
            };
        }
        match self.table.and_then(|t| t.get(field)) {
            None => Ok(None),
            Some(value) => value
                .as_bool()
                .map(Some)
                .with_context(|| tr("config.err.field_bool", &[("field", &field)])),
        }
    }
}

fn bounded_u64(name: &str, value: u64, min: u64, max: u64) -> Result<u64> {
    if !(min..=max).contains(&value) {
        bail!(
            "{}",
            tr(
                "config.err.range",
                &[
                    ("name", &name),
                    ("min", &min),
                    ("max", &max),
                    ("value", &value)
                ]
            )
        );
    }
    Ok(value)
}

fn bounded_usize(name: &str, value: usize, min: usize, max: usize) -> Result<usize> {
    if !(min..=max).contains(&value) {
        bail!(
            "{}",
            tr(
                "config.err.range",
                &[
                    ("name", &name),
                    ("min", &min),
                    ("max", &max),
                    ("value", &value)
                ]
            )
        );
    }
    Ok(value)
}

pub(crate) fn read_text(path: &std::path::Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => {
            Err(error).with_context(|| tr("config.err.read", &[("path", &path.display())]))
        }
    }
}

fn parse_document(path: &std::path::Path, text: &str) -> Result<toml::Value> {
    text.parse()
        .with_context(|| tr("config.err.invalid_toml", &[("path", &path.display())]))
}

pub(crate) fn load_document() -> Result<(PathBuf, toml::Value)> {
    let path = crate::paths::config_file()?;
    let data = parse_document(&path, &read_text(&path)?)?;
    Ok((path, data))
}

impl Config {
    pub fn load() -> Result<Self> {
        let (path, data) = load_document()?;
        Self::from_document(&path, &data)
    }

    /// Parses configuration text without touching the filesystem.
    ///
    /// The same path is used for the file on disk and for a proposed edit, so
    /// `nico config set` can reject a value the runtime would refuse.
    pub fn parse_text(path: &std::path::Path, text: &str) -> Result<Self> {
        Self::parse(path, text)
    }

    fn parse(path: &std::path::Path, text: &str) -> Result<Self> {
        Self::from_document(path, &parse_document(path, text)?)
    }

    pub(crate) fn from_document(path: &std::path::Path, data: &toml::Value) -> Result<Self> {
        let path = path.to_path_buf();
        let top = Reader::new(Some(data));
        let language = match data.get("language") {
            None => crate::i18n::Lang::En,
            Some(value) => value
                .as_str()
                .and_then(crate::i18n::Lang::parse)
                .with_context(|| {
                    tr(
                        "config.err.language_value",
                        &[("supported", &crate::i18n::supported())],
                    )
                })?,
        };
        let provider = top
            .text("NICO_PROVIDER", "provider")
            .unwrap_or_else(|| "deepseek".into());
        if !matches!(provider.as_str(), "deepseek" | "openai") {
            bail!("{}", t("config.err.provider"));
        }
        let model = top
            .text("NICO_MODEL", "model")
            .or_else(|| {
                if provider == "deepseek" {
                    env::var("DEEPSEEK_MODEL")
                        .ok()
                        .or(Some("deepseek-chat".into()))
                } else {
                    None
                }
            })
            .with_context(|| t("config.err.openai_model"))?;
        let effort = top
            .text("NICO_REASONING_EFFORT", "reasoning_effort")
            .unwrap_or_else(|| "medium".into());
        let timeout = match top.integer("NICO_TIMEOUT_SECS", "timeout_secs")? {
            Some(value) => bounded_u64("timeout_secs", u64::try_from(value)?, 5, 600)?,
            None => 120,
        };
        let home = top
            .text("NICO_HOME", "home")
            .map(|value| crate::paths::expand_tilde(&value))
            .transpose()?
            .unwrap_or_else(|| PathBuf::from(".nico"));
        // `docs` and NICO_DOCS are the v0.1.0 names for the workspace root.
        let workspace = top
            .text("NICO_WORKSPACE", "workspace")
            .or_else(|| top.text("NICO_DOCS", "docs"))
            .map(|value| crate::paths::expand_tilde(&value))
            .transpose()?
            .unwrap_or_else(|| PathBuf::from("docs"));
        // History lives inside the workspace by default, so personality, memory,
        // knowledge and raw experience travel as one directory. `home` stays for
        // runtime state only.
        let sessions = top
            .text("NICO_SESSIONS", "sessions")
            .map(|value| crate::paths::expand_tilde(&value))
            .transpose()?
            .unwrap_or_else(|| workspace.join("sessions"));
        let context = top.section("context");
        let context = ContextConfig {
            core_token_budget: match context
                .integer("NICO_CONTEXT_TOKEN_BUDGET", "core_token_budget")?
            {
                Some(value) => bounded_usize(
                    "context.core_token_budget",
                    usize::try_from(value)?,
                    512,
                    64_000,
                )?,
                None => ContextConfig::default().core_token_budget,
            },
            document_bytes: match context
                .integer("NICO_CONTEXT_DOCUMENT_BYTES", "document_bytes")?
            {
                Some(value) => bounded_usize(
                    "context.document_bytes",
                    usize::try_from(value)?,
                    1024,
                    262_144,
                )?,
                None => ContextConfig::default().document_bytes,
            },
            skills_index_bytes: match context
                .integer("NICO_CONTEXT_SKILLS_BYTES", "skills_index_bytes")?
            {
                Some(value) => bounded_usize(
                    "context.skills_index_bytes",
                    usize::try_from(value)?,
                    0,
                    65_536,
                )?,
                None => ContextConfig::default().skills_index_bytes,
            },
        };
        if let Some(web) = data.get("web") {
            let table = web.as_table().with_context(|| t("web.config_table"))?;
            if table
                .get("provider")
                .is_some_and(|v| v.as_str() != Some("deepseek"))
            {
                bail!("{}", t("web.config_provider"));
            }
        }
        let web_enabled = top
            .section("web")
            .boolean("NICO_WEB_ENABLED", "enabled")?
            .unwrap_or(true);
        let skills = parse_skills_config(data)?;
        let dream = top.section("dream");
        let provider_override = dream.text("NICO_DREAM_PROVIDER", "provider");
        if let Some(value) = &provider_override
            && !matches!(value.as_str(), "deepseek" | "openai")
        {
            bail!("{}", t("config.err.dream_provider"));
        }
        let dream = DreamConfig {
            enabled: dream
                .boolean("NICO_DREAM_ENABLED", "enabled")?
                .unwrap_or_else(|| DreamConfig::default().enabled),
            interval_secs: match dream.integer("NICO_DREAM_INTERVAL_SECS", "interval_secs")? {
                Some(value) => {
                    bounded_u64("dream.interval_secs", u64::try_from(value)?, 60, 2_592_000)?
                }
                None => DreamConfig::default().interval_secs,
            },
            idle_secs: match dream.integer("NICO_DREAM_IDLE_SECS", "idle_secs")? {
                Some(value) => bounded_u64("dream.idle_secs", u64::try_from(value)?, 0, 86_400)?,
                None => DreamConfig::default().idle_secs,
            },
            provider: provider_override,
            model: dream.text("NICO_DREAM_MODEL", "model"),
            effort: dream.text("NICO_DREAM_REASONING_EFFORT", "reasoning_effort"),
            max_model_calls: match dream.integer("NICO_DREAM_MAX_MODEL_CALLS", "max_model_calls")? {
                Some(value) => u32::try_from(bounded_u64(
                    "dream.max_model_calls",
                    u64::try_from(value)?,
                    1,
                    64,
                )?)?,
                None => DreamConfig::default().max_model_calls,
            },
            max_tool_calls: match dream.integer("NICO_DREAM_MAX_TOOL_CALLS", "max_tool_calls")? {
                Some(value) => u32::try_from(bounded_u64(
                    "dream.max_tool_calls",
                    u64::try_from(value)?,
                    1,
                    512,
                )?)?,
                None => DreamConfig::default().max_tool_calls,
            },
            run_timeout_secs: match dream.integer("NICO_DREAM_TIMEOUT_SECS", "timeout_secs")? {
                Some(value) => bounded_u64("dream.timeout_secs", u64::try_from(value)?, 10, 3600)?,
                None => DreamConfig::default().run_timeout_secs,
            },
            experience_bytes: match dream
                .integer("NICO_DREAM_EXPERIENCE_BYTES", "experience_bytes")?
            {
                Some(value) => bounded_usize(
                    "dream.experience_bytes",
                    usize::try_from(value)?,
                    1024,
                    65_536,
                )?,
                None => DreamConfig::default().experience_bytes,
            },
        };
        Ok(Self {
            language,
            provider,
            model,
            effort,
            timeout,
            path,
            home,
            workspace,
            sessions,
            deepseek_base: endpoint(
                top.text("NICO_DEEPSEEK_BASE", "deepseek_base"),
                DEFAULT_DEEPSEEK_BASE,
            )?,
            openai_base: endpoint(
                top.text("NICO_OPENAI_BASE", "openai_base"),
                DEFAULT_OPENAI_BASE,
            )?,
            openai_auth_base: endpoint(
                top.text("NICO_OPENAI_AUTH_BASE", "openai_auth_base"),
                DEFAULT_OPENAI_AUTH_BASE,
            )?,
            // Writing is core functionality in v0.2.0; the policy layer decides what is writable.
            allow_write: top
                .boolean("NICO_ALLOW_WRITE", "allow_write")?
                .unwrap_or(true),
            context,
            dream,
            skills,
            web_enabled,
        })
    }
}

fn parse_skills_config(data: &toml::Value) -> Result<SkillsConfig> {
    if let Ok(env_dirs) = env::var("NICO_SKILLS_EXTRA_DIRS") {
        let mut dirs = Vec::new();
        for raw in env::split_paths(&env_dirs) {
            let text = raw.to_string_lossy();
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            dirs.push(crate::paths::expand_tilde(trimmed)?);
        }
        if dirs.len() > 32 {
            bail!(
                "{}",
                tr(
                    "config.err.range",
                    &[
                        ("name", &"skills.extra_dirs"),
                        ("min", &0),
                        ("max", &32),
                        ("value", &dirs.len())
                    ]
                )
            );
        }
        return Ok(SkillsConfig { extra_dirs: dirs });
    }
    let Some(section) = data.get("skills") else {
        return Ok(SkillsConfig::default());
    };
    let table = section
        .as_table()
        .with_context(|| t("skills.config_table"))?;
    let Some(raw_dirs) = table.get("extra_dirs") else {
        return Ok(SkillsConfig::default());
    };
    let array = raw_dirs
        .as_array()
        .with_context(|| t("skills.config_extra_dirs"))?;
    if array.len() > 32 {
        bail!(
            "{}",
            tr(
                "config.err.range",
                &[
                    ("name", &"skills.extra_dirs"),
                    ("min", &0),
                    ("max", &32),
                    ("value", &array.len())
                ]
            )
        );
    }
    let mut dirs = Vec::with_capacity(array.len());
    for item in array {
        let text = item
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .with_context(|| t("skills.config_extra_dirs"))?;
        dirs.push(crate::paths::expand_tilde(text)?);
    }
    Ok(SkillsConfig { extra_dirs: dirs })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> toml::Value {
        text.parse().unwrap()
    }

    #[test]
    fn sections_and_defaults_are_partial() {
        let data = parse("[dream]\nenabled = false\ninterval_secs = 7200\n");
        let dream = Reader::new(Some(&data)).section("dream");
        assert_eq!(
            dream.boolean("NICO_TEST_UNSET_A", "enabled").unwrap(),
            Some(false)
        );
        assert_eq!(
            dream.integer("NICO_TEST_UNSET_B", "interval_secs").unwrap(),
            Some(7200)
        );
        assert!(
            dream
                .integer("NICO_TEST_UNSET_C", "max_tool_calls")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn wrong_types_are_rejected() {
        let data = parse("[context]\ncore_token_budget = \"big\"\n");
        assert!(
            Reader::new(Some(&data))
                .section("context")
                .integer("NICO_TEST_UNSET_D", "core_token_budget")
                .is_err()
        );
    }

    #[test]
    fn ranges_are_enforced() {
        assert!(bounded_u64("x", 4, 5, 600).is_err());
        assert!(bounded_u64("x", 600, 5, 600).is_ok());
        assert!(bounded_usize("x", 0, 1, 2).is_err());
    }
}
