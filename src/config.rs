use crate::i18n::{t, tr};
use anyhow::{Context, Result, bail};
use std::{collections::BTreeMap, env, path::PathBuf};

pub const DEFAULT_DEEPSEEK_BASE: &str = "https://api.deepseek.com";
pub const DEFAULT_OPENAI_BASE: &str = "https://chatgpt.com/backend-api";
pub const DEFAULT_OPENAI_AUTH_BASE: &str = "https://auth.openai.com";

/// Automatic context compaction settings, shared by Awake and Dreaming.
#[derive(Clone, Debug, PartialEq)]
pub struct CompactionConfig {
    pub enabled: bool,
    /// Trigger compaction when context reaches this fraction of the model window (default 0.75).
    pub threshold: f64,
    /// Target fraction of the model window to retain after compaction (default 0.30).
    pub target_ratio: f64,
    /// Optional independent model provider for compaction; unset inherits the active mode.
    pub provider: Option<String>,
    /// Optional independent model name for compaction; unset inherits the active mode.
    pub model: Option<String>,
    /// Optional independent reasoning effort for compaction; unset inherits the active mode.
    pub effort: Option<String>,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold: 0.75,
            target_ratio: 0.30,
            provider: None,
            model: None,
            effort: None,
        }
    }
}

/// Limits applied to core documents and context window / compaction policy.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextConfig {
    /// Explicit model context window override (`None` = `"auto"` from provider metadata/fallback).
    pub window_tokens: Option<usize>,
    /// Budget for core documents, in estimated tokens.
    pub core_token_budget: usize,
    /// Maximum bytes loaded from a single core document.
    pub document_bytes: usize,
    /// Maximum bytes used by the skills index (0 disables it).
    pub skills_index_bytes: usize,
    /// Automatic context compaction configuration.
    pub compaction: CompactionConfig,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self {
            window_tokens: None,
            core_token_budget: 6000,
            document_bytes: 12288,
            skills_index_bytes: 4000,
            compaction: CompactionConfig::default(),
        }
    }
}

/// Configuration for optional external skill sources.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillsConfig {
    /// Additional external read-only skill directories (never scanned by default).
    pub extra_dirs: Vec<PathBuf>,
}

/// Default dynamic model catalog cache TTL (24 hours).
pub const DEFAULT_MODEL_CACHE_TTL_SECS: u64 = 86_400;

/// Explicit per-(provider, model) capability overrides from `[models.<provider>."<model>"]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelOverride {
    pub context_window: Option<usize>,
    pub effective_context_window: Option<usize>,
    pub max_output_tokens: Option<usize>,
    pub input_modalities: Option<Vec<String>>,
}

impl ModelOverride {
    pub fn is_empty(&self) -> bool {
        self.context_window.is_none()
            && self.effective_context_window.is_none()
            && self.max_output_tokens.is_none()
            && self.input_modalities.is_none()
    }
}

/// Dynamic model discovery & per-model override configuration (`[models]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelsConfig {
    /// Automatic catalog refresh interval in seconds (default 86400 = 24 hours).
    pub cache_ttl_secs: u64,
    /// Per-(provider, model) explicit capability overrides.
    pub overrides: BTreeMap<(String, String), ModelOverride>,
}

impl Default for ModelsConfig {
    fn default() -> Self {
        Self {
            cache_ttl_secs: DEFAULT_MODEL_CACHE_TTL_SECS,
            overrides: BTreeMap::new(),
        }
    }
}

impl ModelsConfig {
    pub fn override_for(&self, provider: &str, model: &str) -> Option<&ModelOverride> {
        self.overrides
            .get(&(provider.to_owned(), model.to_owned()))
            .or_else(|| {
                let p = provider.trim().to_ascii_lowercase();
                let m = model.trim().to_ascii_lowercase();
                self.overrides
                    .iter()
                    .find(|((kp, km), _)| {
                        kp.eq_ignore_ascii_case(&p) && km.eq_ignore_ascii_case(&m)
                    })
                    .map(|(_, v)| v)
            })
    }
}

/// Configuration of daily Session Rotation and Dreaming.
///
/// Artificial execution budgets (`max_model_calls`, `max_tool_calls`,
/// `timeout_secs`, `interval_secs`) were removed in v0.6.0. Legacy values in
/// older `config.toml` files are ignored cleanly without failing startup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DreamConfig {
    pub enabled: bool,
    /// Daily local wall-clock rotation/Dreaming time (`HH:MM`, default `"04:00"`).
    pub schedule: String,
    /// `"local"` or an explicit IANA timezone (e.g. `"Asia/Shanghai"`, `"UTC"`).
    pub timezone: String,
    /// Quiet seconds required before starting scheduled rotation/Dreaming.
    pub idle_secs: u64,
    /// Page size for streaming unprocessed experience into Dreaming (not a total cap).
    pub experience_page_bytes: usize,
    /// Optional model override; unset fields inherit the Awake configuration.
    pub provider: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Default for DreamConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            schedule: "04:00".to_owned(),
            timezone: "local".to_owned(),
            idle_secs: 300,
            experience_page_bytes: 32_768,
            provider: None,
            model: None,
            effort: None,
        }
    }
}

impl DreamConfig {
    pub fn parsed_schedule(&self) -> Result<crate::tz::DailyTime> {
        crate::tz::DailyTime::parse(&self.schedule)
    }

    pub fn resolved_timezone(&self) -> Result<crate::tz::TimeZone> {
        crate::tz::TimeZone::resolve(&self.timezone)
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
    /// Runtime state: locks, Dreaming/daily bookkeeping, task recovery state.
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
    pub models: ModelsConfig,
    pub dream: DreamConfig,
    pub skills: SkillsConfig,
    pub web_enabled: bool,
    /// Legacy v0.2–v0.5 execution-budget keys still present in `config.toml`
    /// that are safely ignored (or migrated) in v0.6.0.
    pub deprecated_keys: Vec<String>,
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
    fn float(&self, env_name: &str, field: &str) -> Result<Option<f64>> {
        if let Ok(value) = env::var(env_name) {
            let parsed: f64 = value
                .trim()
                .parse()
                .with_context(|| tr("config.err.env_float", &[("name", &env_name)]))?;
            if !parsed.is_finite() {
                bail!("{}", tr("config.err.env_float", &[("name", &env_name)]));
            }
            return Ok(Some(parsed));
        }
        match self.table.and_then(|t| t.get(field)) {
            None => Ok(None),
            Some(toml::Value::Float(f)) if f.is_finite() => Ok(Some(*f)),
            Some(toml::Value::Integer(n)) => Ok(Some(*n as f64)),
            Some(_) => bail!("{}", tr("config.err.field_float", &[("field", &field)])),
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
    fn has_field(&self, field: &str) -> bool {
        self.table.and_then(|t| t.get(field)).is_some()
    }
}

/// Normalizes an optional per-role effort; unset stays unset (inherit).
fn optional_effort(value: Option<String>) -> Option<String> {
    value.map(|raw| crate::effort::normalize(&raw))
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

fn bounded_f64(name: &str, value: f64, min: f64, max: f64) -> Result<f64> {
    if !value.is_finite() || value < min || value > max {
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

fn parse_window_tokens(context: &Reader<'_>) -> Result<Option<usize>> {
    if let Ok(raw) = env::var("NICO_CONTEXT_WINDOW_TOKENS") {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
            return Ok(None);
        }
        let n: usize = trimmed.parse().with_context(|| {
            tr(
                "config.err.env_int",
                &[("name", &"NICO_CONTEXT_WINDOW_TOKENS")],
            )
        })?;
        return Ok(Some(bounded_usize(
            "context.window_tokens",
            n,
            4_096,
            10_000_000,
        )?));
    }
    match context.table.and_then(|t| t.get("window_tokens")) {
        None => Ok(None),
        Some(toml::Value::String(s)) if s.trim().eq_ignore_ascii_case("auto") => Ok(None),
        Some(toml::Value::Integer(n)) => {
            let n = usize::try_from(*n).with_context(|| {
                tr(
                    "config.err.field_int",
                    &[("field", &"context.window_tokens")],
                )
            })?;
            Ok(Some(bounded_usize(
                "context.window_tokens",
                n,
                4_096,
                10_000_000,
            )?))
        }
        Some(_) => bail!("{}", t("config.err.window_tokens")),
    }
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
        let mut deprecated_keys = Vec::new();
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
        // `auto` (the default) lets each model apply its own reasoning policy; the set of
        // valid levels is provider- and model-specific and is never enumerated here.
        // Loading stays lenient so an older file never blocks startup; `nico config set` and
        // the model commands validate syntax on write, and `nico doctor` reports odd values.
        let effort = crate::effort::normalize(
            &top.text("NICO_REASONING_EFFORT", "reasoning_effort")
                .unwrap_or_default(),
        );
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
        let context_sec = top.section("context");
        let comp_sec = context_sec.section("compaction");
        let comp_provider = comp_sec.text("NICO_CONTEXT_COMPACTION_PROVIDER", "provider");
        if let Some(value) = &comp_provider
            && !matches!(value.as_str(), "deepseek" | "openai")
        {
            bail!("{}", t("config.err.compaction_provider"));
        }
        let threshold = match comp_sec.float("NICO_CONTEXT_COMPACTION_THRESHOLD", "threshold")? {
            Some(value) => bounded_f64("context.compaction.threshold", value, 0.30, 0.95)?,
            None => CompactionConfig::default().threshold,
        };
        let target_ratio =
            match comp_sec.float("NICO_CONTEXT_COMPACTION_TARGET_RATIO", "target_ratio")? {
                Some(value) => bounded_f64("context.compaction.target_ratio", value, 0.10, 0.70)?,
                None => CompactionConfig::default().target_ratio,
            };
        if target_ratio >= threshold {
            bail!("{}", t("config.err.compaction_ratios"));
        }
        let compaction = CompactionConfig {
            enabled: comp_sec
                .boolean("NICO_CONTEXT_COMPACTION_ENABLED", "enabled")?
                .unwrap_or_else(|| CompactionConfig::default().enabled),
            threshold,
            target_ratio,
            provider: comp_provider,
            model: comp_sec.text("NICO_CONTEXT_COMPACTION_MODEL", "model"),
            effort: optional_effort(comp_sec.text(
                "NICO_CONTEXT_COMPACTION_REASONING_EFFORT",
                "reasoning_effort",
            )),
        };
        let context = ContextConfig {
            window_tokens: parse_window_tokens(&context_sec)?,
            core_token_budget: match context_sec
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
            document_bytes: match context_sec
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
            skills_index_bytes: match context_sec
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
            compaction,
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
        let models = parse_models_config(&top, data)?;
        let skills = parse_skills_config(data)?;
        let dream = top.section("dream");
        // Detect removed v0.2–v0.5 execution-limit keys so existing configs
        // migrate smoothly without failing startup, and those limits NEVER apply.
        for legacy in [
            "interval_secs",
            "timeout_secs",
            "max_model_calls",
            "max_tool_calls",
        ] {
            if dream.has_field(legacy) {
                deprecated_keys.push(format!("dream.{legacy}"));
            }
        }
        let provider_override = dream.text("NICO_DREAM_PROVIDER", "provider");
        if let Some(value) = &provider_override
            && !matches!(value.as_str(), "deepseek" | "openai")
        {
            bail!("{}", t("config.err.dream_provider"));
        }
        let schedule = dream
            .text("NICO_DREAM_SCHEDULE", "schedule")
            .unwrap_or_else(|| DreamConfig::default().schedule);
        crate::tz::DailyTime::parse(&schedule)
            .with_context(|| tr("config.err.dream_schedule", &[("value", &schedule)]))?;
        let timezone = dream
            .text("NICO_DREAM_TIMEZONE", "timezone")
            .unwrap_or_else(|| DreamConfig::default().timezone);
        crate::tz::TimeZone::resolve(&timezone)
            .with_context(|| tr("config.err.dream_timezone", &[("value", &timezone)]))?;

        // `experience_page_bytes` controls page size (not a total Dreaming budget).
        // Legacy `experience_bytes` is accepted as a seamless migration alias.
        let experience_page_bytes =
            match dream.integer("NICO_DREAM_EXPERIENCE_PAGE_BYTES", "experience_page_bytes")? {
                Some(value) => bounded_usize(
                    "dream.experience_page_bytes",
                    usize::try_from(value)?,
                    4_096,
                    262_144,
                )?,
                None => match dream.integer("NICO_DREAM_EXPERIENCE_BYTES", "experience_bytes")? {
                    Some(legacy) => {
                        if dream.has_field("experience_bytes") {
                            deprecated_keys.push("dream.experience_bytes".to_owned());
                        }
                        usize::try_from(legacy)
                            .unwrap_or(DreamConfig::default().experience_page_bytes)
                            .clamp(4_096, 262_144)
                    }
                    None => DreamConfig::default().experience_page_bytes,
                },
            };

        let dream = DreamConfig {
            enabled: dream
                .boolean("NICO_DREAM_ENABLED", "enabled")?
                .unwrap_or_else(|| DreamConfig::default().enabled),
            schedule,
            timezone,
            idle_secs: match dream.integer("NICO_DREAM_IDLE_SECS", "idle_secs")? {
                Some(value) => bounded_u64("dream.idle_secs", u64::try_from(value)?, 0, 86_400)?,
                None => DreamConfig::default().idle_secs,
            },
            experience_page_bytes,
            provider: provider_override,
            model: dream.text("NICO_DREAM_MODEL", "model"),
            effort: optional_effort(dream.text("NICO_DREAM_REASONING_EFFORT", "reasoning_effort")),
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
            // Writing is core functionality in v0.2.0+; the policy layer decides what is writable.
            allow_write: top
                .boolean("NICO_ALLOW_WRITE", "allow_write")?
                .unwrap_or(true),
            context,
            models,
            dream,
            skills,
            web_enabled,
            deprecated_keys,
        })
    }
}

fn parse_models_config(top: &Reader<'_>, data: &toml::Value) -> Result<ModelsConfig> {
    let models_sec = top.section("models");
    let cache_ttl_secs = match models_sec.integer("NICO_MODELS_CACHE_TTL_SECS", "cache_ttl_secs")? {
        Some(value) => bounded_u64(
            "models.cache_ttl_secs",
            u64::try_from(value).with_context(|| {
                tr(
                    "config.err.field_int",
                    &[("field", &"models.cache_ttl_secs")],
                )
            })?,
            300,
            604_800,
        )?,
        None => DEFAULT_MODEL_CACHE_TTL_SECS,
    };

    let mut overrides = BTreeMap::new();
    if let Some(section) = data.get("models") {
        let table = section
            .as_table()
            .with_context(|| tr("config.err.field_table", &[("field", &"models")]))?;
        for provider in ["deepseek", "openai"] {
            let Some(provider_val) = table.get(provider) else {
                continue;
            };
            let provider_table = provider_val.as_table().with_context(|| {
                let field = format!("models.{provider}");
                tr("config.err.field_table", &[("field", &field)])
            })?;
            for (model_id, model_val) in provider_table {
                let model_table = model_val.as_table().with_context(|| {
                    let field = format!("models.{provider}.{model_id}");
                    tr("config.err.field_table", &[("field", &field)])
                })?;
                let parse_opt_usize =
                    |key: &str, min: usize, max: usize| -> Result<Option<usize>> {
                        let Some(val) = model_table.get(key) else {
                            return Ok(None);
                        };
                        let field = format!("models.{provider}.{model_id}.{key}");
                        let raw = val
                            .as_integer()
                            .with_context(|| tr("config.err.field_int", &[("field", &field)]))?;
                        let n = usize::try_from(raw)
                            .with_context(|| tr("config.err.field_int", &[("field", &field)]))?;
                        Ok(Some(bounded_usize(&field, n, min, max)?))
                    };
                let context_window = parse_opt_usize("context_window", 4_096, 10_000_000)?;
                let effective_context_window =
                    parse_opt_usize("effective_context_window", 4_096, 10_000_000)?;
                if let (Some(cw), Some(ew)) = (context_window, effective_context_window)
                    && ew > cw
                {
                    let field = format!("models.{provider}.{model_id}.effective_context_window");
                    bail!(
                        "{}",
                        tr(
                            "config.err.range",
                            &[
                                ("name", &field),
                                ("min", &4_096usize),
                                ("max", &cw),
                                ("value", &ew)
                            ]
                        )
                    );
                }
                let max_output_tokens = parse_opt_usize("max_output_tokens", 256, 2_000_000)?;
                let input_modalities = if let Some(val) = model_table.get("input_modalities") {
                    let field = format!("models.{provider}.{model_id}.input_modalities");
                    let arr = val
                        .as_array()
                        .with_context(|| tr("config.err.field_array", &[("field", &field)]))?;
                    let mut list = Vec::with_capacity(arr.len());
                    for item in arr {
                        let text = item
                            .as_str()
                            .map(|s| s.trim().to_ascii_lowercase())
                            .filter(|s| !s.is_empty())
                            .with_context(|| tr("config.err.field_array", &[("field", &field)]))?;
                        if !list.contains(&text) {
                            list.push(text);
                        }
                    }
                    Some(list)
                } else {
                    None
                };
                let entry = ModelOverride {
                    context_window,
                    effective_context_window,
                    max_output_tokens,
                    input_modalities,
                };
                if !entry.is_empty() {
                    overrides.insert((provider.to_owned(), model_id.clone()), entry);
                }
            }
        }
    }

    Ok(ModelsConfig {
        cache_ttl_secs,
        overrides,
    })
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
        let data = parse("[dream]\nenabled = false\nschedule = \"03:30\"\n");
        let dream = Reader::new(Some(&data)).section("dream");
        assert_eq!(
            dream.boolean("NICO_TEST_UNSET_A", "enabled").unwrap(),
            Some(false)
        );
        assert_eq!(
            dream.text("NICO_TEST_UNSET_B", "schedule"),
            Some("03:30".to_owned())
        );
    }

    #[test]
    fn legacy_execution_limits_load_cleanly_and_are_ignored() {
        let cfg = Config::parse_text(
            std::path::Path::new("config.toml"),
            r#"
provider = "deepseek"
model = "deepseek-chat"

[dream]
enabled = true
interval_secs = 86400
idle_secs = 120
timeout_secs = 300
max_model_calls = 16
max_tool_calls = 80
experience_bytes = 65536
"#,
        )
        .unwrap();
        assert_eq!(cfg.dream.schedule, "04:00");
        assert_eq!(cfg.dream.timezone, "local");
        assert_eq!(cfg.dream.idle_secs, 120);
        assert_eq!(cfg.dream.experience_page_bytes, 65_536);
        assert!(
            cfg.deprecated_keys
                .contains(&"dream.interval_secs".to_owned())
        );
        assert!(
            cfg.deprecated_keys
                .contains(&"dream.max_model_calls".to_owned())
        );
        assert!(
            cfg.deprecated_keys
                .contains(&"dream.max_tool_calls".to_owned())
        );
        assert!(
            cfg.deprecated_keys
                .contains(&"dream.timeout_secs".to_owned())
        );
    }

    #[test]
    fn compaction_and_window_config_validate_properly() {
        let cfg = Config::parse_text(
            std::path::Path::new("config.toml"),
            r#"
[context]
window_tokens = 128000

[context.compaction]
enabled = true
threshold = 0.80
target_ratio = 0.25
provider = "deepseek"
model = "deepseek-chat"
"#,
        )
        .unwrap();
        assert_eq!(cfg.context.window_tokens, Some(128_000));
        assert_eq!(cfg.context.compaction.threshold, 0.80);
        assert_eq!(cfg.context.compaction.target_ratio, 0.25);
        assert_eq!(cfg.context.compaction.provider.as_deref(), Some("deepseek"));

        // target_ratio >= threshold must be rejected.
        assert!(
            Config::parse_text(
                std::path::Path::new("config.toml"),
                "[context.compaction]\nthreshold = 0.50\ntarget_ratio = 0.50\n"
            )
            .is_err()
        );
    }

    #[test]
    fn reasoning_effort_defaults_to_auto_and_old_values_still_load() {
        let path = std::path::Path::new("config.toml");
        // An older file that never mentioned effort keeps working and now defers to
        // the model's own policy instead of the old global `medium` default.
        let legacy =
            Config::parse_text(path, "provider = \"deepseek\"\nmodel = \"deepseek-chat\"\n")
                .unwrap();
        assert_eq!(legacy.effort, "auto");
        assert!(legacy.dream.effort.is_none());
        assert!(legacy.context.compaction.effort.is_none());

        // An explicit old value is preserved (normalized), never silently rewritten.
        let explicit = Config::parse_text(
            path,
            "reasoning_effort = \" MEDIUM \"\n[dream]\nreasoning_effort = \"XHigh\"\n",
        )
        .unwrap();
        assert_eq!(explicit.effort, "medium");
        assert_eq!(explicit.dream.effort.as_deref(), Some("xhigh"));

        // A level invented after this release is not rejected at load time.
        let future = Config::parse_text(path, "reasoning_effort = \"ultra-2\"\n").unwrap();
        assert_eq!(future.effort, "ultra-2");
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
