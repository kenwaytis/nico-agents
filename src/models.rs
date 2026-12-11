//! Dynamic model catalog discovery, local file caching, and unified capability resolution.
//!
//! > The provider is the source of truth for model capabilities.
//!
//! Nico fetches model metadata directly from each configured provider:
//! - DeepSeek API: `GET {deepseek_base}/models`
//! - OpenAI ChatGPT / Codex Subscription: `GET {openai_base}/codex/models?client_version=...`
//!
//! Results are stored as human-readable JSON documents under `<state>/models/<provider>.json`
//! (atomic `0600` writes, zero database, zero credentials stored). Resolution merges metadata
//! field-by-field in strict priority order:
//! 1. Explicit per-(provider, model) user override (`[models.<provider>."<model>"]`)
//!    or legacy `[context] window_tokens` (scoped strictly to the primary Awake model).
//! 2. Fresh dynamic provider metadata (`Provider`, within TTL & matching endpoint/auth scope).
//! 3. Last-known valid cached provider metadata (`Cached`, preserved across offline/errors).
//! 4. Verified built-in static table (`Builtin`, offline fallback only).
//! 5. Explicitly diagnosed conservative fallback (`FallbackConservative`, 32,768 tokens).

use crate::{
    agent::Settings,
    auth,
    config::{Config, ModelOverride},
    context::{
        CONSERVATIVE_FALLBACK_MAX_OUTPUT, CONSERVATIVE_FALLBACK_WINDOW, ContextWindowSource,
        ModelCapabilities,
    },
    model::ImageSupport,
    openai, paths,
    runtime::now_ms,
};
use anyhow::{Context, Result, bail};
use fs2::FileExt;
use futures_util::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::watch;

/// Current on-disk JSON schema version for `<state>/models/<provider>.json`.
pub const CACHE_FORMAT_VERSION: u32 = 1;
/// Hard cap on a single `/models` HTTP response body (2 MiB).
const MAX_CATALOG_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Upper bound on automatic discovery HTTP timeouts so startup/turns never stall.
const DISCOVERY_TIMEOUT_CAP_SECS: u64 = 12;
/// Base cooldown after a failed automatic refresh attempt (5 minutes).
const BASE_FAILURE_COOLDOWN_MS: u64 = 300_000;
/// Maximum cooldown between repeated automatic refresh failures (60 minutes).
const MAX_FAILURE_COOLDOWN_MS: u64 = 3_600_000;
/// Periodic check interval for the long-running background refresher in `serve`.
const BACKGROUND_CHECK_INTERVAL_SECS: u64 = 3_600;

/// Model availability as advertised by the provider catalog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelAvailability {
    /// Listed and callable for normal use.
    Available,
    /// Callable by explicit model ID, but hidden from default model pickers.
    Hidden,
    /// Explicitly marked unavailable or unsupported in the API.
    Unavailable,
    /// Availability was not declared by the provider.
    #[default]
    Unknown,
}

impl ModelAvailability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Hidden => "hidden",
            Self::Unavailable => "unavailable",
            Self::Unknown => "unknown",
        }
    }

    fn from_str(s: &str) -> Self {
        match s {
            "available" => Self::Available,
            "hidden" => Self::Hidden,
            "unavailable" => Self::Unavailable,
            _ => Self::Unknown,
        }
    }
}

/// Tri-state capability support when a provider may omit a field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CapabilityState {
    Supported,
    Unsupported,
    #[default]
    Unknown,
}

impl CapabilityState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Unsupported => "unsupported",
            Self::Unknown => "unknown",
        }
    }

    fn from_str(s: &str) -> Self {
        match s {
            "supported" => Self::Supported,
            "unsupported" => Self::Unsupported,
            _ => Self::Unknown,
        }
    }
}

/// One model entry returned by a provider's catalog endpoint or built-in fallback table.
///
/// Missing fields stay `None` / `Unknown` — Nico never fabricates metadata a provider did not supply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogModelEntry {
    pub provider: String,
    pub id: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub owned_by: Option<String>,
    /// Nominal total context window (input + output), in tokens.
    pub context_window_tokens: Option<usize>,
    /// Maximum context window allowed by provider override, if advertised (e.g. Codex).
    pub max_context_window_tokens: Option<usize>,
    /// Effective usable context window when explicitly provided by the provider.
    pub effective_context_window_tokens: Option<usize>,
    /// Effective usable context window percentage when explicitly provided by the provider.
    pub effective_context_window_percent: Option<u8>,
    /// Provider-supplied automatic compaction token ceiling, if any.
    pub auto_compact_token_limit: Option<usize>,
    /// Maximum output tokens per completion, if provided.
    pub max_output_tokens: Option<usize>,
    /// Accepted input modalities (e.g. `["text", "image"]`), `None` if omitted.
    pub input_modalities: Option<Vec<String>>,
    /// Generated output modalities (e.g. `["text"]`), `None` if omitted.
    pub output_modalities: Option<Vec<String>>,
    /// Explicit tool-calling capability when advertised by the provider.
    pub tool_calling: CapabilityState,
    /// Supported reasoning effort levels, `None` if omitted.
    pub reasoning_efforts: Option<Vec<String>>,
    /// Default reasoning effort level, if advertised.
    pub default_reasoning_effort: Option<String>,
    pub availability: ModelAvailability,
    /// Optional ordering hint from provider (lower = higher priority).
    pub priority: Option<i32>,
}

impl CatalogModelEntry {
    pub fn to_json(&self) -> Value {
        json!({
            "provider": self.provider,
            "id": self.id,
            "display_name": self.display_name,
            "description": self.description,
            "owned_by": self.owned_by,
            "context_window_tokens": self.context_window_tokens,
            "max_context_window_tokens": self.max_context_window_tokens,
            "effective_context_window_tokens": self.effective_context_window_tokens,
            "effective_context_window_percent": self.effective_context_window_percent,
            "auto_compact_token_limit": self.auto_compact_token_limit,
            "max_output_tokens": self.max_output_tokens,
            "input_modalities": self.input_modalities,
            "output_modalities": self.output_modalities,
            "tool_calling": self.tool_calling.as_str(),
            "reasoning_efforts": self.reasoning_efforts,
            "default_reasoning_effort": self.default_reasoning_effort,
            "availability": self.availability.as_str(),
            "priority": self.priority,
        })
    }

    pub fn from_json(value: &Value, default_provider: &str) -> Option<Self> {
        let obj = value.as_object()?;
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?
            .to_owned();
        let provider = obj
            .get("provider")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_provider)
            .to_owned();
        Some(Self {
            provider,
            id,
            display_name: opt_non_empty_str(obj.get("display_name")),
            description: opt_non_empty_str(obj.get("description")),
            owned_by: opt_non_empty_str(obj.get("owned_by")),
            context_window_tokens: opt_pos_usize(obj.get("context_window_tokens")),
            max_context_window_tokens: opt_pos_usize(obj.get("max_context_window_tokens")),
            effective_context_window_tokens: opt_pos_usize(
                obj.get("effective_context_window_tokens"),
            ),
            effective_context_window_percent: obj
                .get("effective_context_window_percent")
                .and_then(Value::as_u64)
                .filter(|&v| (1..=100).contains(&v))
                .map(|v| v as u8),
            auto_compact_token_limit: opt_pos_usize(obj.get("auto_compact_token_limit")),
            max_output_tokens: opt_pos_usize(obj.get("max_output_tokens")),
            input_modalities: opt_string_list(obj.get("input_modalities"), true),
            output_modalities: opt_string_list(obj.get("output_modalities"), true),
            tool_calling: obj
                .get("tool_calling")
                .and_then(Value::as_str)
                .map(CapabilityState::from_str)
                .unwrap_or(CapabilityState::Unknown),
            reasoning_efforts: opt_string_list(obj.get("reasoning_efforts"), false),
            default_reasoning_effort: opt_non_empty_str(obj.get("default_reasoning_effort")),
            availability: obj
                .get("availability")
                .and_then(Value::as_str)
                .map(ModelAvailability::from_str)
                .unwrap_or(ModelAvailability::Unknown),
            priority: obj
                .get("priority")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok()),
        })
    }

    pub fn image_support(&self) -> ImageSupport {
        match &self.input_modalities {
            Some(modalities) => {
                if modalities.iter().any(|m| m.eq_ignore_ascii_case("image")) {
                    ImageSupport::Supported
                } else if !modalities.is_empty() {
                    ImageSupport::Unsupported
                } else {
                    ImageSupport::Unknown
                }
            }
            None => ImageSupport::Unknown,
        }
    }
}

/// On-disk cached provider catalog (`<state>/models/<provider>.json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderCatalogCache {
    pub version: u32,
    pub provider: String,
    pub endpoint: String,
    /// One-way salted SHA-256 fingerprint of the credential/account scope (never a secret).
    pub auth_scope: String,
    pub source: String,
    /// Timestamp (Unix ms) of the last successful fetch that populated `models`. `0` if never fetched.
    pub fetched_at_ms: u64,
    pub etag: Option<String>,
    pub last_refresh_attempt_ms: u64,
    pub consecutive_failures: u32,
    pub last_refresh_error: Option<String>,
    pub models: Vec<CatalogModelEntry>,
}

impl ProviderCatalogCache {
    pub fn has_valid_models(&self) -> bool {
        self.fetched_at_ms > 0 && !self.models.is_empty()
    }

    pub fn matches_scope(&self, endpoint: &str, auth_scope: &str) -> bool {
        self.endpoint == endpoint && self.auth_scope == auth_scope
    }

    pub fn is_fresh(&self, now: u64, ttl_secs: u64) -> bool {
        if !self.has_valid_models() {
            return false;
        }
        let ttl_ms = ttl_secs.saturating_mul(1000);
        now.saturating_sub(self.fetched_at_ms) < ttl_ms
    }

    pub fn failure_cooldown_ms(&self) -> u64 {
        if self.consecutive_failures == 0 {
            return 0;
        }
        let shift = self.consecutive_failures.saturating_sub(1).min(4);
        BASE_FAILURE_COOLDOWN_MS
            .saturating_mul(1u64 << shift)
            .min(MAX_FAILURE_COOLDOWN_MS)
    }

    pub fn in_failure_cooldown(&self, now: u64) -> bool {
        if self.consecutive_failures == 0 || self.last_refresh_attempt_ms == 0 {
            return false;
        }
        now.saturating_sub(self.last_refresh_attempt_ms) < self.failure_cooldown_ms()
    }

    pub fn find_model(&self, model: &str) -> Option<&CatalogModelEntry> {
        let trimmed = model.trim();
        self.models.iter().find(|m| m.id == trimmed).or_else(|| {
            self.models
                .iter()
                .find(|m| m.id.eq_ignore_ascii_case(trimmed))
        })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "version": self.version,
            "provider": self.provider,
            "endpoint": self.endpoint,
            "auth_scope": self.auth_scope,
            "source": self.source,
            "fetched_at_ms": self.fetched_at_ms,
            "etag": self.etag,
            "last_refresh_attempt_ms": self.last_refresh_attempt_ms,
            "consecutive_failures": self.consecutive_failures,
            "last_refresh_error": self.last_refresh_error,
            "models": self.models.iter().map(CatalogModelEntry::to_json).collect::<Vec<_>>(),
        })
    }

    pub fn from_json(value: &Value, expected_provider: &str) -> Result<Self> {
        let obj = value
            .as_object()
            .context("model catalog cache root must be a JSON object")?;
        let version = obj
            .get("version")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .context("model catalog cache missing version")?;
        if version != CACHE_FORMAT_VERSION {
            bail!("unsupported model catalog cache version {version}");
        }
        let provider = obj
            .get("provider")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .context("model catalog cache missing provider")?
            .to_owned();
        if provider != expected_provider {
            bail!(
                "model catalog cache provider mismatch: expected `{expected_provider}`, found `{provider}`"
            );
        }
        let endpoint = obj
            .get("endpoint")
            .and_then(Value::as_str)
            .context("model catalog cache missing endpoint")?
            .to_owned();
        let auth_scope = obj
            .get("auth_scope")
            .and_then(Value::as_str)
            .unwrap_or("none")
            .to_owned();
        let source = obj
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("provider_api")
            .to_owned();
        let fetched_at_ms = obj
            .get("fetched_at_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let etag = opt_non_empty_str(obj.get("etag"));
        let last_refresh_attempt_ms = obj
            .get("last_refresh_attempt_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let consecutive_failures = obj
            .get("consecutive_failures")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0);
        let last_refresh_error = opt_non_empty_str(obj.get("last_refresh_error"));
        let raw_models = obj
            .get("models")
            .and_then(Value::as_array)
            .context("model catalog cache missing models array")?;
        let mut models = Vec::with_capacity(raw_models.len());
        for item in raw_models {
            if let Some(entry) = CatalogModelEntry::from_json(item, &provider) {
                models.push(entry);
            }
        }
        Ok(Self {
            version,
            provider,
            endpoint,
            auth_scope,
            source,
            fetched_at_ms,
            etag,
            last_refresh_attempt_ms,
            consecutive_failures,
            last_refresh_error,
            models,
        })
    }
}

/// Offline inspection status of a provider's local catalog cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheStatus {
    /// Valid cache matching current endpoint & auth scope, within TTL.
    Fresh,
    /// Valid cache matching current endpoint & auth scope, past TTL.
    Stale,
    /// Cache exists on disk, but endpoint or auth scope has changed since it was fetched.
    ScopeMismatch,
    /// No valid catalog has been fetched yet (file missing or only failed attempts recorded).
    Missing,
    /// Cache file could not be parsed and will be rebuilt on next refresh.
    Corrupted(String),
}

impl CacheStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Stale => "stale",
            Self::ScopeMismatch => "scope_mismatch",
            Self::Missing => "missing",
            Self::Corrupted(_) => "corrupted",
        }
    }
}

/// Offline snapshot of one provider's cache state (never touches the network).
#[derive(Clone, Debug)]
pub struct ProviderCacheInspection {
    pub provider: String,
    pub endpoint: String,
    pub status: CacheStatus,
    pub cache: Option<ProviderCatalogCache>,
}

/// Result of attempting to refresh or inspect a provider catalog.
#[derive(Clone, Debug)]
pub struct ProviderCatalogView {
    pub provider: String,
    pub endpoint: String,
    pub cache_status: CacheStatus,
    pub fetched_at_ms: Option<u64>,
    pub refreshed: bool,
    pub refresh_error: Option<String>,
    pub models: Vec<CatalogModelEntry>,
    pub source: &'static str,
}

// ---------------------------------------------------------------------------
// Paths, scope fingerprinting, and atomic cache I/O
// ---------------------------------------------------------------------------

pub fn cache_dir(home: &Path) -> PathBuf {
    home.join("models")
}

pub fn cache_path(home: &Path, provider: &str) -> PathBuf {
    cache_dir(home).join(format!("{provider}.json"))
}

fn lock_path(home: &Path, provider: &str) -> PathBuf {
    cache_dir(home).join(format!("{provider}.lock"))
}

pub fn catalog_endpoint(settings: &Settings, provider: &str) -> String {
    match provider {
        "deepseek" => format!("{}/models", settings.deepseek_base.trim_end_matches('/')),
        "openai" => format!(
            "{}/codex/models",
            settings.openai_base.trim_end_matches('/')
        ),
        other => other.to_owned(),
    }
}

pub fn catalog_endpoint_from_config(config: &Config, provider: &str) -> String {
    match provider {
        "deepseek" => format!("{}/models", config.deepseek_base.trim_end_matches('/')),
        "openai" => format!("{}/codex/models", config.openai_base.trim_end_matches('/')),
        other => other.to_owned(),
    }
}

fn hash_scope(provider: &str, material: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"nico-model-scope:");
    hasher.update(provider.as_bytes());
    hasher.update(b":");
    hasher.update(material.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

fn resolve_deepseek_key_offline(settings: &Settings) -> Option<String> {
    if let Some(key) = &settings.deepseek_key
        && auth::deepseek_key_usable(key)
    {
        return Some(key.clone());
    }
    if let Some(dir) = &settings.credentials_dir {
        if let Ok(key) = std::fs::read_to_string(dir.join("deepseek.key")) {
            let trimmed = key.trim();
            if auth::deepseek_key_usable(trimmed) {
                return Some(trimmed.to_owned());
            }
        }
        return None;
    }
    auth::deepseek().ok()
}

fn resolve_openai_dir(settings: &Settings) -> Option<PathBuf> {
    match &settings.credentials_dir {
        Some(dir) => Some(dir.clone()),
        None => auth::directory().ok(),
    }
}

/// Computes a secret-free fingerprint identifying the active account/key scope
/// for `provider`, so switching API keys or ChatGPT accounts invalidates stale catalogs.
pub fn auth_scope_fingerprint(settings: &Settings, provider: &str) -> String {
    match provider {
        "deepseek" => match resolve_deepseek_key_offline(settings) {
            Some(key) => hash_scope("deepseek", &key),
            None => "none".to_owned(),
        },
        "openai" => {
            let acct =
                resolve_openai_dir(settings).and_then(|dir| openai::account_id_from_dir(&dir));
            match acct {
                Some(id) => hash_scope("openai", &id),
                None => "none".to_owned(),
            }
        }
        _ => "none".to_owned(),
    }
}

pub fn provider_has_credentials(settings: &Settings, provider: &str) -> bool {
    match provider {
        "deepseek" => resolve_deepseek_key_offline(settings).is_some(),
        "openai" => match &settings.credentials_dir {
            Some(dir) => dir.join("openai.json").is_file(),
            None => auth::openai_present(),
        },
        _ => false,
    }
}

enum CacheLoad {
    Missing,
    Loaded(ProviderCatalogCache),
    Corrupted(String),
}

fn load_cache_raw(home: &Path, provider: &str) -> CacheLoad {
    let path = cache_path(home, provider);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return CacheLoad::Missing,
        Err(e) => return CacheLoad::Corrupted(format!("cannot read cache: {e}")),
    };
    let value: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return CacheLoad::Corrupted(format!("invalid JSON: {e}")),
    };
    match ProviderCatalogCache::from_json(&value, provider) {
        Ok(cache) => CacheLoad::Loaded(cache),
        Err(e) => CacheLoad::Corrupted(e.to_string()),
    }
}

pub fn save_cache(home: &Path, cache: &ProviderCatalogCache) -> Result<()> {
    let path = cache_path(home, &cache.provider);
    let bytes = serde_json::to_vec_pretty(&cache.to_json())?;
    paths::write_atomic(&path, &bytes, true)
}

fn try_lock_provider(home: &Path, provider: &str) -> Result<Option<std::fs::File>> {
    let dir = cache_dir(home);
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).truncate(false).write(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let file = opts.open(lock_path(home, provider))?;
    match file.try_lock_exclusive() {
        Ok(()) => Ok(Some(file)),
        Err(_) => Ok(None),
    }
}

async fn acquire_provider_lock(
    home: &Path,
    provider: &str,
    wait: bool,
) -> Result<Option<std::fs::File>> {
    let attempts = if wait { 30 } else { 1 };
    for idx in 0..attempts {
        if let Some(lock) = try_lock_provider(home, provider)? {
            return Ok(Some(lock));
        }
        if idx + 1 < attempts {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    Ok(None)
}

/// Inspects a provider's local catalog cache offline (never makes network calls).
pub fn inspect_provider_offline(
    settings: &Settings,
    provider: &str,
    now: u64,
) -> ProviderCacheInspection {
    let endpoint = catalog_endpoint(settings, provider);
    let scope = auth_scope_fingerprint(settings, provider);
    match load_cache_raw(&settings.home, provider) {
        CacheLoad::Missing => ProviderCacheInspection {
            provider: provider.to_owned(),
            endpoint,
            status: CacheStatus::Missing,
            cache: None,
        },
        CacheLoad::Corrupted(err) => ProviderCacheInspection {
            provider: provider.to_owned(),
            endpoint,
            status: CacheStatus::Corrupted(err),
            cache: None,
        },
        CacheLoad::Loaded(cache) => {
            if !cache.has_valid_models() {
                return ProviderCacheInspection {
                    provider: provider.to_owned(),
                    endpoint,
                    status: CacheStatus::Missing,
                    cache: Some(cache),
                };
            }
            if !cache.matches_scope(&endpoint, &scope) {
                return ProviderCacheInspection {
                    provider: provider.to_owned(),
                    endpoint,
                    status: CacheStatus::ScopeMismatch,
                    cache: Some(cache),
                };
            }
            let status = if cache.is_fresh(now, settings.models.cache_ttl_secs) {
                CacheStatus::Fresh
            } else {
                CacheStatus::Stale
            };
            ProviderCacheInspection {
                provider: provider.to_owned(),
                endpoint,
                status,
                cache: Some(cache),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Provider response parsers (DeepSeek /models & OpenAI Codex /codex/models)
// ---------------------------------------------------------------------------

/// Parses DeepSeek `GET /models` JSON response.
///
/// Tolerates partial metadata and unknown fields; never fabricates omitted fields.
pub fn parse_deepseek_catalog(body: &[u8]) -> Result<Vec<CatalogModelEntry>> {
    let root: Value =
        serde_json::from_slice(body).context("invalid JSON from DeepSeek /models endpoint")?;
    let data = root
        .get("data")
        .and_then(Value::as_array)
        .context("DeepSeek /models response missing `data` array")?;
    let mut entries = Vec::with_capacity(data.len());
    for item in data {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(id) = opt_non_empty_str(obj.get("id")) else {
            continue;
        };
        let display_name = opt_non_empty_str(obj.get("name"));
        let description = opt_non_empty_str(obj.get("description"));
        let owned_by = opt_non_empty_str(obj.get("owned_by"));

        let context_window_tokens = opt_pos_usize(obj.get("context_window"))
            .or_else(|| opt_pos_usize(obj.get("context_length")));
        let effective_context_window_percent = obj
            .get("effective_context_window_percent")
            .and_then(Value::as_u64)
            .filter(|&v| (1..=100).contains(&v))
            .map(|v| v as u8);
        let effective_context_window_tokens = opt_pos_usize(obj.get("effective_context_window"))
            .or_else(|| {
                compute_effective_from_percent(
                    context_window_tokens,
                    effective_context_window_percent,
                )
            });
        let max_output_tokens = opt_pos_usize(obj.get("max_output_tokens"))
            .or_else(|| opt_pos_usize(obj.get("max_completion_tokens")));
        let input_modalities = opt_string_list(obj.get("input_modalities"), true);
        let output_modalities = opt_string_list(obj.get("output_modalities"), true);

        let effort_obj = obj.get("effort").and_then(Value::as_object);
        let reasoning_efforts = effort_obj
            .and_then(|e| opt_string_list(e.get("supported_levels"), false))
            .or_else(|| opt_string_list(obj.get("supported_reasoning_levels"), false));
        let default_reasoning_effort = effort_obj
            .and_then(|e| opt_non_empty_str(e.get("default_level")))
            .or_else(|| opt_non_empty_str(obj.get("default_reasoning_level")));

        let tool_calling = parse_optional_bool(
            obj.get("supports_tools")
                .or_else(|| obj.get("capabilities").and_then(|c| c.get("tools"))),
        );

        let availability = match (
            obj.get("available").and_then(Value::as_bool),
            obj.get("status").and_then(Value::as_str),
        ) {
            (Some(false), _) => ModelAvailability::Unavailable,
            (_, Some(s))
                if s.eq_ignore_ascii_case("unavailable") || s.eq_ignore_ascii_case("disabled") =>
            {
                ModelAvailability::Unavailable
            }
            _ => ModelAvailability::Available,
        };

        entries.push(CatalogModelEntry {
            provider: "deepseek".to_owned(),
            id,
            display_name,
            description,
            owned_by,
            context_window_tokens,
            max_context_window_tokens: None,
            effective_context_window_tokens,
            effective_context_window_percent,
            auto_compact_token_limit: opt_pos_usize(obj.get("auto_compact_token_limit")),
            max_output_tokens,
            input_modalities,
            output_modalities,
            tool_calling,
            reasoning_efforts,
            default_reasoning_effort,
            availability,
            priority: None,
        });
    }
    Ok(entries)
}

/// Parses OpenAI ChatGPT / Codex `GET /codex/models?client_version=...` JSON response.
///
/// Follows upstream `openai/codex` `ModelsResponse` / `ModelInfo` conventions while
/// remaining resilient to omitted or newly added fields.
pub fn parse_openai_catalog(body: &[u8]) -> Result<Vec<CatalogModelEntry>> {
    let root: Value =
        serde_json::from_slice(body).context("invalid JSON from OpenAI Codex /models endpoint")?;
    let models = root
        .get("models")
        .and_then(Value::as_array)
        .context("OpenAI Codex /models response missing `models` array")?;
    let mut entries = Vec::with_capacity(models.len());
    for item in models {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(id) =
            opt_non_empty_str(obj.get("slug")).or_else(|| opt_non_empty_str(obj.get("id")))
        else {
            continue;
        };
        let display_name = opt_non_empty_str(obj.get("display_name"))
            .or_else(|| opt_non_empty_str(obj.get("name")));
        let description = opt_non_empty_str(obj.get("description"));
        let owned_by = opt_non_empty_str(obj.get("owned_by"));

        let raw_cw = opt_pos_usize(obj.get("context_window"));
        let max_cw = opt_pos_usize(obj.get("max_context_window"));
        // Matches upstream Codex `ModelInfo::resolved_context_window()`.
        let context_window_tokens = raw_cw.or(max_cw);

        let effective_context_window_percent = obj
            .get("effective_context_window_percent")
            .and_then(Value::as_u64)
            .filter(|&v| (1..=100).contains(&v))
            .map(|v| v as u8);
        let effective_context_window_tokens = opt_pos_usize(obj.get("effective_context_window"))
            .or_else(|| {
                compute_effective_from_percent(
                    context_window_tokens,
                    effective_context_window_percent,
                )
            });
        let auto_compact_token_limit = opt_pos_usize(obj.get("auto_compact_token_limit"));
        let max_output_tokens = opt_pos_usize(obj.get("max_output_tokens"))
            .or_else(|| opt_pos_usize(obj.get("max_completion_tokens")));
        let input_modalities = opt_string_list(obj.get("input_modalities"), true);
        let output_modalities = opt_string_list(obj.get("output_modalities"), true);

        let reasoning_efforts = parse_codex_reasoning_levels(obj.get("supported_reasoning_levels"));
        let default_reasoning_effort = opt_non_empty_str(obj.get("default_reasoning_level"))
            .or_else(|| opt_non_empty_str(obj.get("default_reasoning_effort")));

        let tool_calling = if obj.get("supports_tools").and_then(Value::as_bool) == Some(false) {
            CapabilityState::Unsupported
        } else if obj
            .get("supports_parallel_tool_calls")
            .and_then(Value::as_bool)
            == Some(true)
            || obj.get("supports_tools").and_then(Value::as_bool) == Some(true)
        {
            CapabilityState::Supported
        } else {
            CapabilityState::Unknown
        };

        let supported_in_api = obj.get("supported_in_api").and_then(Value::as_bool);
        let visibility = obj
            .get("visibility")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase());
        let availability = match (supported_in_api, visibility.as_deref()) {
            (Some(false), _) | (_, Some("none")) => ModelAvailability::Unavailable,
            (_, Some("hide")) => ModelAvailability::Hidden,
            (_, Some("list")) | (Some(true), _) => ModelAvailability::Available,
            _ => ModelAvailability::Unknown,
        };

        let priority = obj
            .get("priority")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok());

        entries.push(CatalogModelEntry {
            provider: "openai".to_owned(),
            id,
            display_name,
            description,
            owned_by,
            context_window_tokens,
            max_context_window_tokens: max_cw,
            effective_context_window_tokens,
            effective_context_window_percent,
            auto_compact_token_limit,
            max_output_tokens,
            input_modalities,
            output_modalities,
            tool_calling,
            reasoning_efforts,
            default_reasoning_effort,
            availability,
            priority,
        });
    }

    // Preserve provider ordering within equal priorities; put explicit priorities first.
    entries.sort_by_key(|m| (m.priority.is_none(), m.priority.unwrap_or(i32::MAX)));
    Ok(entries)
}

fn parse_codex_reasoning_levels(val: Option<&Value>) -> Option<Vec<String>> {
    let arr = val?.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let effort = match item {
            Value::String(s) => Some(s.trim()),
            Value::Object(map) => map.get("effort").and_then(Value::as_str).map(str::trim),
            _ => None,
        };
        if let Some(effort) = effort.filter(|s| !s.is_empty())
            && !out.iter().any(|existing: &String| existing == effort)
        {
            out.push(effort.to_owned());
        }
    }
    Some(out)
}

fn compute_effective_from_percent(
    context_window: Option<usize>,
    percent: Option<u8>,
) -> Option<usize> {
    let cw = context_window?;
    let pct = percent?;
    if pct == 0 || pct > 100 {
        return None;
    }
    Some(((cw as u128).saturating_mul(u128::from(pct)) / 100) as usize)
}

fn opt_non_empty_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn opt_pos_usize(val: Option<&Value>) -> Option<usize> {
    val.and_then(Value::as_u64)
        .filter(|&v| v > 0)
        .and_then(|v| usize::try_from(v).ok())
}

fn opt_string_list(val: Option<&Value>, lowercase: bool) -> Option<Vec<String>> {
    let arr = val?.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let normalized = if lowercase {
                s.to_ascii_lowercase()
            } else {
                s.to_owned()
            };
            if !out.contains(&normalized) {
                out.push(normalized);
            }
        }
    }
    Some(out)
}

fn parse_optional_bool(val: Option<&Value>) -> CapabilityState {
    match val.and_then(Value::as_bool) {
        Some(true) => CapabilityState::Supported,
        Some(false) => CapabilityState::Unsupported,
        None => CapabilityState::Unknown,
    }
}

// ---------------------------------------------------------------------------
// Network fetchers (reuse existing credentials, endpoints, and HTTP client)
// ---------------------------------------------------------------------------

async fn fetch_deepseek_models(
    settings: &Settings,
    timeout_secs: u64,
    etag: Option<&str>,
) -> Result<openai::ModelsFetchResponse> {
    let key = resolve_deepseek_key_offline(settings)
        .context("missing DeepSeek API key for model discovery")?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()?;
    let url = catalog_endpoint(settings, "deepseek");
    let mut req = client
        .get(&url)
        .bearer_auth(&key)
        .header("accept", "application/json");
    if let Some(etag) = etag.filter(|s| !s.is_empty()) {
        req = req.header(reqwest::header::IF_NONE_MATCH, etag);
    }
    let response = req.send().await.context("DeepSeek models request failed")?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(openai::ModelsFetchResponse::NotModified);
    }
    if !response.status().is_success() {
        let status = response.status();
        let err_body = response.text().await.unwrap_or_default();
        let detail = crate::context::sanitize_provider_error(&err_body);
        if detail.is_empty() {
            bail!("DeepSeek models HTTP status {status}");
        }
        bail!("DeepSeek models HTTP status {status}: {detail}");
    }
    let next_etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("DeepSeek models stream interrupted")?;
        if body.len().saturating_add(chunk.len()) > MAX_CATALOG_RESPONSE_BYTES {
            bail!("DeepSeek models response exceeded 2 MiB limit");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(openai::ModelsFetchResponse::Ok {
        body,
        etag: next_etag,
    })
}

async fn fetch_openai_models(
    settings: &Settings,
    timeout_secs: u64,
    etag: Option<&str>,
) -> Result<openai::ModelsFetchResponse> {
    let dir = match &settings.credentials_dir {
        Some(dir) => dir.clone(),
        None => auth::prepare()?,
    };
    let client = openai::Client::new(
        &settings.openai_base,
        &settings.openai_auth_base,
        dir,
        timeout_secs,
    )?;
    client.fetch_models(etag).await
}

/// Refreshes one provider's local model catalog cache.
///
/// - When `force == false`, skips the network if a fresh matching cache already exists
///   or if recent failures are still inside the backoff cooldown window.
/// - When a refresh fails, any existing valid cache is preserved intact; only backoff
///   attempt metadata is updated.
pub async fn refresh_provider(
    settings: &Settings,
    provider: &str,
    force: bool,
) -> Result<ProviderCatalogView> {
    if !matches!(provider, "deepseek" | "openai") {
        bail!("unsupported model provider `{provider}`");
    }
    let endpoint = catalog_endpoint(settings, provider);
    let scope = auth_scope_fingerprint(settings, provider);
    let now = now_ms();

    let existing_valid = match load_cache_raw(&settings.home, provider) {
        CacheLoad::Loaded(cache) if cache.matches_scope(&endpoint, &scope) => Some(cache),
        _ => None,
    };

    if !force && let Some(cache) = &existing_valid {
        if cache.is_fresh(now, settings.models.cache_ttl_secs) {
            return Ok(ProviderCatalogView {
                provider: provider.to_owned(),
                endpoint,
                cache_status: CacheStatus::Fresh,
                fetched_at_ms: Some(cache.fetched_at_ms),
                refreshed: false,
                refresh_error: None,
                models: cache.models.clone(),
                source: "provider",
            });
        }
        if cache.in_failure_cooldown(now) {
            return Ok(view_from_fallback(
                provider,
                endpoint,
                Some(cache),
                cache.last_refresh_error.clone(),
            ));
        }
    }

    // Acquire per-provider lock to prevent concurrent refresh storms across processes/tasks.
    let _lock = match acquire_provider_lock(&settings.home, provider, force).await? {
        Some(lock) => lock,
        None => {
            // Another task is already refreshing; return best local view without blocking.
            return Ok(view_from_fallback(
                provider,
                endpoint,
                existing_valid.as_ref(),
                None,
            ));
        }
    };

    // Re-check after acquiring lock in case another process just refreshed.
    let now = now_ms();
    let existing_after_lock = match load_cache_raw(&settings.home, provider) {
        CacheLoad::Loaded(cache) if cache.matches_scope(&endpoint, &scope) => Some(cache),
        _ => None,
    };
    if !force
        && let Some(cache) = &existing_after_lock
        && cache.is_fresh(now, settings.models.cache_ttl_secs)
    {
        return Ok(ProviderCatalogView {
            provider: provider.to_owned(),
            endpoint,
            cache_status: CacheStatus::Fresh,
            fetched_at_ms: Some(cache.fetched_at_ms),
            refreshed: false,
            refresh_error: None,
            models: cache.models.clone(),
            source: "provider",
        });
    }

    let timeout_secs = settings.timeout.clamp(3, DISCOVERY_TIMEOUT_CAP_SECS);
    // Only send ETag when we actually have a matching cached model list to preserve on 304.
    let etag = if force {
        None
    } else {
        existing_after_lock
            .as_ref()
            .filter(|c| c.has_valid_models())
            .and_then(|c| c.etag.as_deref())
    };

    let fetch_result = match provider {
        "deepseek" => fetch_deepseek_models(settings, timeout_secs, etag).await,
        "openai" => fetch_openai_models(settings, timeout_secs, etag).await,
        _ => unreachable!(),
    };

    let completed_ms = now_ms();
    match fetch_result {
        Ok(openai::ModelsFetchResponse::NotModified) => {
            if let Some(mut cache) = existing_after_lock.filter(|c| c.has_valid_models()) {
                cache.fetched_at_ms = completed_ms;
                cache.last_refresh_attempt_ms = completed_ms;
                cache.consecutive_failures = 0;
                cache.last_refresh_error = None;
                let _ = save_cache(&settings.home, &cache);
                return Ok(ProviderCatalogView {
                    provider: provider.to_owned(),
                    endpoint,
                    cache_status: CacheStatus::Fresh,
                    fetched_at_ms: Some(cache.fetched_at_ms),
                    refreshed: true,
                    refresh_error: None,
                    models: cache.models,
                    source: "provider",
                });
            }
            // Server returned 304 despite no valid local cache; treat as transient failure.
            let err_msg =
                "provider returned 304 Not Modified without a local cached catalog".to_owned();
            if force {
                bail!("{err_msg}");
            }
            Ok(view_from_fallback(provider, endpoint, None, Some(err_msg)))
        }
        Ok(openai::ModelsFetchResponse::Ok { body, etag }) => {
            let parsed = match provider {
                "deepseek" => parse_deepseek_catalog(&body),
                "openai" => parse_openai_catalog(&body),
                _ => unreachable!(),
            };
            match parsed {
                Ok(models) => {
                    let cache = ProviderCatalogCache {
                        version: CACHE_FORMAT_VERSION,
                        provider: provider.to_owned(),
                        endpoint: endpoint.clone(),
                        auth_scope: scope,
                        source: "provider_api".to_owned(),
                        fetched_at_ms: completed_ms,
                        etag,
                        last_refresh_attempt_ms: completed_ms,
                        consecutive_failures: 0,
                        last_refresh_error: None,
                        models: models.clone(),
                    };
                    let _ = save_cache(&settings.home, &cache);
                    Ok(ProviderCatalogView {
                        provider: provider.to_owned(),
                        endpoint,
                        cache_status: CacheStatus::Fresh,
                        fetched_at_ms: Some(completed_ms),
                        refreshed: true,
                        refresh_error: None,
                        models,
                        source: "provider",
                    })
                }
                Err(err) => {
                    let sanitized = crate::setup::one_line(&err);
                    record_refresh_failure(
                        &settings.home,
                        provider,
                        &endpoint,
                        &scope,
                        existing_after_lock.as_ref(),
                        completed_ms,
                        &sanitized,
                    );
                    if force {
                        return Err(err);
                    }
                    Ok(view_from_fallback(
                        provider,
                        endpoint,
                        existing_after_lock.as_ref(),
                        Some(sanitized),
                    ))
                }
            }
        }
        Err(err) => {
            let sanitized = crate::setup::one_line(&err);
            record_refresh_failure(
                &settings.home,
                provider,
                &endpoint,
                &scope,
                existing_after_lock.as_ref(),
                completed_ms,
                &sanitized,
            );
            if force {
                return Err(err);
            }
            Ok(view_from_fallback(
                provider,
                endpoint,
                existing_after_lock.as_ref(),
                Some(sanitized),
            ))
        }
    }
}

fn record_refresh_failure(
    home: &Path,
    provider: &str,
    endpoint: &str,
    scope: &str,
    existing: Option<&ProviderCatalogCache>,
    attempt_ms: u64,
    error_message: &str,
) {
    let next = match existing {
        Some(prev) => {
            let mut copy = prev.clone();
            // Never overwrite valid `models` or `fetched_at_ms` on failure!
            copy.last_refresh_attempt_ms = attempt_ms;
            copy.consecutive_failures = copy.consecutive_failures.saturating_add(1);
            copy.last_refresh_error = Some(error_message.to_owned());
            copy
        }
        None => ProviderCatalogCache {
            version: CACHE_FORMAT_VERSION,
            provider: provider.to_owned(),
            endpoint: endpoint.to_owned(),
            auth_scope: scope.to_owned(),
            source: "provider_api".to_owned(),
            fetched_at_ms: 0,
            etag: None,
            last_refresh_attempt_ms: attempt_ms,
            consecutive_failures: 1,
            last_refresh_error: Some(error_message.to_owned()),
            models: Vec::new(),
        },
    };
    let _ = save_cache(home, &next);
}

fn view_from_fallback(
    provider: &str,
    endpoint: String,
    existing: Option<&ProviderCatalogCache>,
    refresh_error: Option<String>,
) -> ProviderCatalogView {
    if let Some(cache) = existing
        && cache.has_valid_models()
    {
        return ProviderCatalogView {
            provider: provider.to_owned(),
            endpoint,
            cache_status: CacheStatus::Stale,
            fetched_at_ms: Some(cache.fetched_at_ms),
            refreshed: false,
            refresh_error,
            models: cache.models.clone(),
            source: "cached",
        };
    }
    ProviderCatalogView {
        provider: provider.to_owned(),
        endpoint,
        cache_status: CacheStatus::Missing,
        fetched_at_ms: None,
        refreshed: false,
        refresh_error,
        models: Vec::new(),
        source: "none",
    }
}

/// Fetches a catalog for an interactive selector (`nico setup`, `nico model`, `/model`).
///
/// `force` bypasses the cache TTL and the failure cooldown, which is right for an
/// explicit "show me the current list" request; the runtime slash commands pass
/// `false` so a chat command never hammers the provider. Without credentials this
/// is a purely local read of the cached catalog, falling back cleanly when offline.
pub async fn picker_view(settings: &Settings, provider: &str, force: bool) -> ProviderCatalogView {
    if !provider_has_credentials(settings, provider) {
        let insp = inspect_provider_offline(settings, provider, now_ms());
        return match insp.cache {
            Some(c) if c.has_valid_models() && insp.status != CacheStatus::ScopeMismatch => {
                let is_fresh = insp.status == CacheStatus::Fresh;
                ProviderCatalogView {
                    provider: provider.to_owned(),
                    endpoint: insp.endpoint,
                    cache_status: insp.status,
                    fetched_at_ms: Some(c.fetched_at_ms),
                    refreshed: false,
                    refresh_error: None,
                    models: c.models,
                    source: if is_fresh { "provider" } else { "cached" },
                }
            }
            _ => ProviderCatalogView {
                provider: provider.to_owned(),
                endpoint: insp.endpoint,
                cache_status: insp.status,
                fetched_at_ms: None,
                refreshed: false,
                refresh_error: None,
                models: Vec::new(),
                source: "none",
            },
        };
    }

    match refresh_provider(settings, provider, force).await {
        Ok(view) => view,
        Err(err) => {
            let insp = inspect_provider_offline(settings, provider, now_ms());
            let err_line = crate::setup::one_line(&err);
            match insp.cache {
                Some(c) if c.has_valid_models() && insp.status != CacheStatus::ScopeMismatch => {
                    ProviderCatalogView {
                        provider: provider.to_owned(),
                        endpoint: insp.endpoint,
                        cache_status: CacheStatus::Stale,
                        fetched_at_ms: Some(c.fetched_at_ms),
                        refreshed: false,
                        refresh_error: Some(err_line),
                        models: c.models,
                        source: "cached",
                    }
                }
                _ => ProviderCatalogView {
                    provider: provider.to_owned(),
                    endpoint: insp.endpoint,
                    cache_status: insp.status,
                    fetched_at_ms: None,
                    refreshed: false,
                    refresh_error: Some(err_line),
                    models: Vec::new(),
                    source: "none",
                },
            }
        }
    }
}

/// Fetches a catalog for the interactive setup wizard, which always asks the
/// provider for the current list.
pub async fn discover_for_picker(settings: &Settings, provider: &str) -> ProviderCatalogView {
    picker_view(settings, provider, true).await
}

/// Best-effort refresh triggered when the user configures a provider/model or authenticates.
/// Never fails the caller; returns silently if offline or credentials are missing.
pub async fn refresh_best_effort(
    settings: &Settings,
    provider: &str,
    required_model: Option<&str>,
) {
    if !provider_has_credentials(settings, provider) {
        return;
    }
    let insp = inspect_provider_offline(settings, provider, now_ms());
    let needs_refresh = match (&insp.status, &insp.cache) {
        (CacheStatus::Fresh, Some(cache)) => required_model
            .filter(|m| !m.trim().is_empty())
            .is_some_and(|m| cache.find_model(m).is_none()),
        _ => true,
    };
    if !needs_refresh {
        return;
    }
    // If cache is fresh except the requested model is unknown, force bypass of TTL
    // (still respecting failure cooldown when cache already recorded a recent error).
    let force_for_unknown = insp.status == CacheStatus::Fresh
        && insp
            .cache
            .as_ref()
            .is_none_or(|c| !c.in_failure_cooldown(now_ms()));
    let _ = refresh_provider(settings, provider, force_for_unknown).await;
}

/// Unique providers referenced by explicit configuration: Awake plus any
/// Dreaming / Compaction override. Used by read-only listings (`nico models`).
pub fn configured_providers(settings: &Settings) -> Vec<String> {
    let mut set = BTreeSet::new();
    set.insert(settings.provider.clone());
    if let Some(p) = &settings.dream.provider {
        set.insert(p.clone());
    }
    if let Some(p) = &settings.context.compaction.provider {
        set.insert(p.clone());
    }
    set.into_iter().collect()
}

/// Providers actually used by Awake, Dreaming and Compaction, with inheritance
/// resolved and duplicates removed (Awake first).
///
/// Compaction runs in both modes, so an inherited compaction provider resolves to
/// the Awake provider for Awake turns and to the Dreaming provider for Dreaming
/// turns; both are included. This is what the background refresher uses, so a
/// provider switched at runtime keeps its catalog up to date without a restart.
pub fn effective_role_providers(settings: &Settings) -> Vec<String> {
    let mut providers: Vec<String> = Vec::with_capacity(3);
    let mut push = |provider: &str| {
        let provider = provider.trim();
        if !provider.is_empty() && !providers.iter().any(|existing| existing == provider) {
            providers.push(provider.to_owned());
        }
    };
    let awake = settings.provider.clone();
    let dreaming = settings
        .dream
        .provider
        .clone()
        .unwrap_or_else(|| awake.clone());
    let compaction = settings.context.compaction.provider.clone();
    push(&awake);
    push(&dreaming);
    push(compaction.as_deref().unwrap_or(&awake));
    push(compaction.as_deref().unwrap_or(&dreaming));
    providers
}

/// Refreshes the catalogs of every provider the current roles actually use.
///
/// `settings` must already reflect the configuration for this cycle. Providers
/// without credentials are skipped, duplicates are refreshed once, and
/// `refresh_provider` keeps its existing TTL, failure cooldown and fallback
/// behavior.
pub async fn refresh_role_providers(settings: &Settings) {
    for provider in effective_role_providers(settings) {
        if provider_has_credentials(settings, &provider) {
            let _ = refresh_provider(settings, &provider, false).await;
        }
    }
}

/// One background refresher cycle: re-read the model-selection fields from the
/// current configuration (environment overrides included), then refresh the
/// providers those roles resolve to.
///
/// A broken configuration never stops the refresher: the previous selection is
/// kept and the error is reported once per cycle.
pub async fn refresh_cycle(settings: &mut Settings) {
    match Config::load() {
        Ok(config) => settings.refresh_model_selection(&config),
        Err(error) => eprintln!(
            "{}",
            crate::i18n::tr(
                "model.runtime.config_unreadable",
                &[("error", &crate::setup::one_line(&error))]
            )
        ),
    }
    refresh_role_providers(settings).await;
}

/// Lightweight background refresher spawned by `nico serve`.
///
/// Refreshes missing/expired catalogs once on startup (without blocking the
/// receive loop) and periodically checks every hour for 24h TTL expiry. Every
/// cycle, including the startup one, re-reads the configuration first, so a
/// provider switched from the CLI or WeChat participates without a restart.
pub async fn scheduler(mut settings: Settings, mut stop: watch::Receiver<bool>) {
    // Startup refresh check (non-blocking relative to WeChat receive loop).
    tokio::select! {
        _ = refresh_cycle(&mut settings) => {}
        _ = stop.changed() => return,
    }

    let mut interval = tokio::time::interval(Duration::from_secs(BACKGROUND_CHECK_INTERVAL_SECS));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Skip the immediate first tick since we just ran startup refresh.
    interval.tick().await;

    loop {
        tokio::select! {
            _ = stop.changed() => break,
            _ = interval.tick() => {
                refresh_cycle(&mut settings).await;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Verified built-in static fallback table (offline fallback ONLY)
// ---------------------------------------------------------------------------

/// Reliable built-in fallback metadata for documented models when dynamic
/// provider metadata and local cache are unavailable.
pub fn builtin_model_entry(provider: &str, model: &str) -> Option<CatalogModelEntry> {
    let lower = model.trim().to_ascii_lowercase();
    match provider {
        "deepseek" => {
            if lower == "deepseek-flash" {
                Some(builtin(
                    "deepseek",
                    "deepseek-flash",
                    Some("DeepSeek-V4.1-Flash"),
                    1_048_576,
                    Some(393_216),
                    &["text", "image"],
                    Some(&["low", "high", "max"]),
                    Some("high"),
                ))
            } else if lower == "deepseek-v4-pro" {
                Some(builtin(
                    "deepseek",
                    "deepseek-v4-pro",
                    Some("DeepSeek-V4-Pro"),
                    1_048_576,
                    Some(393_216),
                    &["text"],
                    Some(&["low", "high", "max"]),
                    Some("high"),
                ))
            } else if lower == "deepseek-reasoner" || lower.starts_with("deepseek-r1") {
                Some(builtin(
                    "deepseek",
                    model,
                    None,
                    128_000,
                    Some(64_000),
                    &["text"],
                    // Legacy IDs: `deepseek-chat` is the non-thinking and
                    // `deepseek-reasoner` the thinking mode of the same family; neither
                    // takes a per-request effort. (A live catalog entry overrides this.)
                    Some(&[]),
                    None,
                ))
            } else if lower == "deepseek-chat"
                || lower.starts_with("deepseek-v3")
                || lower.starts_with("deepseek-coder")
            {
                Some(builtin(
                    "deepseek",
                    model,
                    None,
                    128_000,
                    Some(8_192),
                    &["text"],
                    // Legacy IDs: `deepseek-chat` is the non-thinking and
                    // `deepseek-reasoner` the thinking mode of the same family; neither
                    // takes a per-request effort. (A live catalog entry overrides this.)
                    Some(&[]),
                    None,
                ))
            } else {
                None
            }
        }
        "openai" => {
            if lower.starts_with("gpt-5") || lower.starts_with("codex-") {
                Some(builtin(
                    "openai",
                    model,
                    None,
                    272_000,
                    None,
                    &["text", "image"],
                    None,
                    None,
                ))
            } else if lower.starts_with("gpt-4.1") {
                Some(builtin(
                    "openai",
                    model,
                    None,
                    1_047_576,
                    Some(32_768),
                    &["text", "image"],
                    None,
                    None,
                ))
            } else if lower.starts_with("gpt-4o") {
                Some(builtin(
                    "openai",
                    model,
                    None,
                    128_000,
                    Some(16_384),
                    &["text", "image"],
                    None,
                    None,
                ))
            } else if lower == "o1-mini"
                || lower.starts_with("o1-mini-")
                || lower == "o3-mini"
                || lower.starts_with("o3-mini-")
            {
                Some(builtin(
                    "openai",
                    model,
                    None,
                    200_000,
                    Some(100_000),
                    &["text"],
                    None,
                    None,
                ))
            } else if lower == "o3"
                || lower.starts_with("o3-")
                || lower.starts_with("o4-")
                || lower == "o1"
                || lower.starts_with("o1-")
            {
                Some(builtin(
                    "openai",
                    model,
                    None,
                    200_000,
                    Some(100_000),
                    &["text", "image"],
                    None,
                    None,
                ))
            } else if lower.starts_with("gpt-3.5") {
                Some(builtin(
                    "openai",
                    model,
                    None,
                    16_385,
                    Some(4_096),
                    &["text"],
                    None,
                    None,
                ))
            } else {
                None
            }
        }
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn builtin(
    provider: &str,
    id: &str,
    display_name: Option<&str>,
    context_window_tokens: usize,
    max_output_tokens: Option<usize>,
    input_modalities: &[&str],
    reasoning_efforts: Option<&[&str]>,
    default_reasoning_effort: Option<&str>,
) -> CatalogModelEntry {
    CatalogModelEntry {
        provider: provider.to_owned(),
        id: id.to_owned(),
        display_name: display_name.map(str::to_owned),
        description: None,
        owned_by: Some(provider.to_owned()),
        context_window_tokens: Some(context_window_tokens),
        max_context_window_tokens: None,
        effective_context_window_tokens: None,
        effective_context_window_percent: None,
        auto_compact_token_limit: None,
        max_output_tokens,
        input_modalities: Some(input_modalities.iter().map(|s| (*s).to_owned()).collect()),
        output_modalities: Some(vec!["text".to_owned()]),
        tool_calling: CapabilityState::Unknown,
        reasoning_efforts: reasoning_efforts
            .map(|list| list.iter().map(|s| (*s).to_owned()).collect()),
        default_reasoning_effort: default_reasoning_effort.map(str::to_owned),
        availability: ModelAvailability::Unknown,
        priority: None,
    }
}

// ---------------------------------------------------------------------------
// Unified field-level capability resolution
// ---------------------------------------------------------------------------

/// Computes a practical per-request output token reserve.
///
/// Crucially, this NEVER reserves the model's full `max_output_tokens` (e.g.
/// 393,216 tokens on DeepSeek V4) as a fixed per-request deduction.
pub fn practical_output_reserve(
    effective_window: usize,
    max_output_tokens: Option<usize>,
) -> usize {
    match max_output_tokens {
        Some(max_out) => max_out.min(effective_window / 8).clamp(512, 16_384),
        None => (effective_window / 16).clamp(1_024, 16_384),
    }
}

/// Resolves capabilities for `(provider, model)` offline using local cache,
/// user overrides, and built-in fallback (never hits the network).
///
/// `legacy_global_window` applies ONLY when the caller is resolving the primary
/// Awake model (never leaking Awake's global override onto a different Dreaming
/// or Compaction model).
pub fn resolve_capabilities_offline(
    settings: &Settings,
    provider: &str,
    model: &str,
    is_primary_model: bool,
    now: u64,
) -> ModelCapabilities {
    let inspection = inspect_provider_offline(settings, provider, now);
    let (catalog_entry, catalog_source, fetched_at_ms) =
        match (&inspection.status, &inspection.cache) {
            (CacheStatus::Fresh, Some(cache)) => (
                cache.find_model(model).cloned(),
                Some(ContextWindowSource::Provider),
                Some(cache.fetched_at_ms),
            ),
            (CacheStatus::Stale, Some(cache)) => (
                cache.find_model(model).cloned(),
                Some(ContextWindowSource::Cached),
                Some(cache.fetched_at_ms),
            ),
            _ => (None, None, None),
        };

    let per_model_override = settings.models.override_for(provider, model);
    let legacy_window = if is_primary_model {
        settings.context.window_tokens
    } else {
        None
    };

    merge_capabilities(
        provider,
        model,
        per_model_override,
        legacy_window,
        catalog_entry.as_ref(),
        catalog_source,
        fetched_at_ms,
    )
}

/// Resolves capabilities for `(provider, model)` asynchronously, triggering a
/// bounded dynamic refresh only when needed (missing/expired/mismatched cache or
/// model not present in fresh cache) and respecting backoff cooldowns.
pub async fn resolve_capabilities_async(
    settings: &Settings,
    provider: &str,
    model: &str,
    is_primary_model: bool,
) -> ModelCapabilities {
    let now = now_ms();
    let inspection = inspect_provider_offline(settings, provider, now);
    let should_refresh = if !provider_has_credentials(settings, provider) {
        false
    } else {
        match (&inspection.status, &inspection.cache) {
            (CacheStatus::Fresh, Some(cache)) => {
                // Model not yet known in current catalog -> try refreshing once if not in cooldown.
                cache.find_model(model).is_none() && !cache.in_failure_cooldown(now)
            }
            (CacheStatus::Stale, Some(cache)) => !cache.in_failure_cooldown(now),
            (CacheStatus::ScopeMismatch | CacheStatus::Corrupted(_), _) => true,
            (CacheStatus::Missing, Some(cache)) => !cache.in_failure_cooldown(now),
            (CacheStatus::Missing, None) => true,
            _ => false,
        }
    };

    if should_refresh {
        let force_unknown_model = inspection.status == CacheStatus::Fresh;
        let _ = refresh_provider(settings, provider, force_unknown_model).await;
    }

    resolve_capabilities_offline(settings, provider, model, is_primary_model, now_ms())
}

/// Merges capability fields in priority order:
/// 1. Per-model user override
/// 2. Legacy global `context.window_tokens` (primary model only)
/// 3. Dynamic/cached provider entry
/// 4. Built-in static entry
/// 5. Explicit conservative fallback
pub fn merge_capabilities(
    provider: &str,
    model: &str,
    per_model_override: Option<&ModelOverride>,
    legacy_global_window: Option<usize>,
    catalog_entry: Option<&CatalogModelEntry>,
    catalog_source: Option<ContextWindowSource>,
    fetched_at_ms: Option<u64>,
) -> ModelCapabilities {
    let builtin = builtin_model_entry(provider, model);

    // 1. Nominal context window + source (field-level fallback).
    let (context_window_tokens, window_source, diagnostic) = if let Some(explicit) =
        per_model_override.and_then(|o| o.context_window)
    {
        (explicit, ContextWindowSource::Configured, None)
    } else if let Some(explicit) = legacy_global_window {
        (explicit, ContextWindowSource::Configured, None)
    } else if let Some(cw) = catalog_entry.and_then(|e| e.context_window_tokens) {
        (
            cw,
            catalog_source.unwrap_or(ContextWindowSource::Provider),
            None,
        )
    } else if let Some(cw) = builtin.as_ref().and_then(|e| e.context_window_tokens) {
        (cw, ContextWindowSource::Builtin, None)
    } else {
        (
            CONSERVATIVE_FALLBACK_WINDOW,
            ContextWindowSource::FallbackConservative,
            Some(format!(
                "Unrecognized model `{provider}/{model}`; using conservative {CONSERVATIVE_FALLBACK_WINDOW}-token fallback context window. Run `nico models --refresh` or configure `[models.{provider}.\"{model}\"]` if this model supports a larger window."
            )),
        )
    };

    // 2. Effective context window (ONLY populated when override or provider explicitly gives one).
    let effective_context_window_tokens = per_model_override
        .and_then(|o| o.effective_context_window)
        .or_else(|| {
            // If user overrode context_window explicitly, do not apply a stale provider effective window
            // that belongs to a different nominal window size.
            if window_source == ContextWindowSource::Configured {
                None
            } else {
                catalog_entry.and_then(|e| e.effective_context_window_tokens)
            }
        })
        .map(|ew| ew.min(context_window_tokens));

    let auto_compact_token_limit = if window_source == ContextWindowSource::Configured {
        None
    } else {
        catalog_entry.and_then(|e| e.auto_compact_token_limit)
    };

    // 3. Maximum output tokens (stays None if neither override, provider, nor builtin supplies it).
    let max_output_tokens = per_model_override
        .and_then(|o| o.max_output_tokens)
        .or_else(|| catalog_entry.and_then(|e| e.max_output_tokens))
        .or_else(|| builtin.as_ref().and_then(|e| e.max_output_tokens));

    let effective_base = effective_context_window_tokens.unwrap_or(context_window_tokens);
    let output_reserve_tokens = if window_source == ContextWindowSource::FallbackConservative
        && max_output_tokens.is_none()
    {
        practical_output_reserve(effective_base, Some(CONSERVATIVE_FALLBACK_MAX_OUTPUT))
    } else {
        practical_output_reserve(effective_base, max_output_tokens)
    };

    // 4. Input modalities & image support (field-level fallback).
    let input_modalities = per_model_override
        .and_then(|o| o.input_modalities.clone())
        .or_else(|| catalog_entry.and_then(|e| e.input_modalities.clone()))
        .or_else(|| builtin.as_ref().and_then(|e| e.input_modalities.clone()));

    let image_support = match &input_modalities {
        Some(mods) => {
            if mods.iter().any(|m| m.eq_ignore_ascii_case("image")) {
                ImageSupport::Supported
            } else if !mods.is_empty() {
                ImageSupport::Unsupported
            } else {
                ImageSupport::Unknown
            }
        }
        None => crate::model::image_support(provider, model),
    };

    let output_modalities = catalog_entry
        .and_then(|e| e.output_modalities.clone())
        .or_else(|| builtin.as_ref().and_then(|e| e.output_modalities.clone()));

    let tool_calling = catalog_entry
        .map(|e| e.tool_calling)
        .filter(|&s| s != CapabilityState::Unknown)
        .unwrap_or(CapabilityState::Unknown);

    let reasoning_efforts = catalog_entry
        .and_then(|e| e.reasoning_efforts.clone())
        .or_else(|| builtin.as_ref().and_then(|e| e.reasoning_efforts.clone()));

    let default_reasoning_effort = catalog_entry
        .and_then(|e| e.default_reasoning_effort.clone())
        .or_else(|| {
            builtin
                .as_ref()
                .and_then(|e| e.default_reasoning_effort.clone())
        });

    let display_name = catalog_entry
        .and_then(|e| e.display_name.clone())
        .or_else(|| builtin.as_ref().and_then(|e| e.display_name.clone()));

    let availability = catalog_entry
        .map(|e| e.availability)
        .unwrap_or(ModelAvailability::Unknown);

    let metadata_source = if per_model_override.is_some() || legacy_global_window.is_some() {
        if catalog_entry.is_some() && window_source != ContextWindowSource::Configured {
            catalog_source.unwrap_or(ContextWindowSource::Provider)
        } else {
            ContextWindowSource::Configured
        }
    } else if catalog_entry.is_some() {
        catalog_source.unwrap_or(ContextWindowSource::Provider)
    } else if builtin.is_some() {
        ContextWindowSource::Builtin
    } else {
        ContextWindowSource::FallbackConservative
    };

    ModelCapabilities {
        provider: provider.to_owned(),
        model: model.to_owned(),
        display_name,
        context_window_tokens,
        effective_context_window_tokens,
        auto_compact_token_limit,
        max_output_tokens,
        output_reserve_tokens,
        input_modalities,
        output_modalities,
        tool_calling,
        reasoning_efforts,
        default_reasoning_effort,
        availability,
        metadata_source,
        window_source,
        fetched_at_ms: if catalog_entry.is_some() {
            fetched_at_ms
        } else {
            None
        },
        image_support,
        diagnostic,
    }
}

/// Built-in default model ID for a provider when nothing is configured yet.
///
/// This is only a starting point for a fresh configuration; the provider
/// catalog remains the source of truth for what actually exists.
pub fn default_model(provider: &str) -> String {
    match provider {
        "deepseek" => "deepseek-chat".to_owned(),
        _ => String::new(),
    }
}

/// Formats a token count concisely for menus/tables (e.g. `1,048,576` or `1048576`).
pub fn format_tokens_compact(tokens: usize) -> String {
    if tokens >= 1_000_000 && tokens.is_multiple_of(1_048_576) {
        format!("{}M", tokens / 1_048_576)
    } else if tokens >= 1_000_000 && tokens.is_multiple_of(1_000_000) {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000 && tokens.is_multiple_of(1_000) {
        format!("{}K", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_official_deepseek_models_response_with_extra_fields() {
        let raw = br#"{
            "object": "list",
            "data": [
                {
                    "id": "deepseek-flash",
                    "object": "model",
                    "owned_by": "deepseek",
                    "name": "DeepSeek-V4.1-Flash",
                    "context_window": 1048576,
                    "max_output_tokens": 393216,
                    "input_modalities": ["text", "image"],
                    "output_modalities": ["text"],
                    "effort": {
                        "supported_levels": ["low", "high", "max"],
                        "default_level": "high"
                    },
                    "api_capabilities": {
                        "anthropic_messages": {
                            "system_prompt_update": "in-history",
                            "tool_update": "addition-only"
                        }
                    },
                    "future_unknown_field": {"nested": true}
                },
                {
                    "id": "deepseek-v4-pro",
                    "object": "model",
                    "owned_by": "deepseek",
                    "name": "DeepSeek-V4-Pro",
                    "context_window": 1048576,
                    "max_output_tokens": 393216,
                    "input_modalities": ["text"],
                    "output_modalities": ["text"],
                    "effort": {
                        "supported_levels": ["low", "high", "max"],
                        "default_level": "high"
                    }
                }
            ]
        }"#;
        let models = parse_deepseek_catalog(raw).unwrap();
        assert_eq!(models.len(), 2);

        let flash = &models[0];
        assert_eq!(flash.id, "deepseek-flash");
        assert_eq!(flash.display_name.as_deref(), Some("DeepSeek-V4.1-Flash"));
        assert_eq!(flash.context_window_tokens, Some(1_048_576));
        assert_eq!(flash.max_output_tokens, Some(393_216));
        assert_eq!(flash.image_support(), ImageSupport::Supported);
        assert_eq!(
            flash.reasoning_efforts.as_deref(),
            Some(&["low".to_owned(), "high".to_owned(), "max".to_owned()][..])
        );
        assert_eq!(flash.default_reasoning_effort.as_deref(), Some("high"));
        assert_eq!(flash.tool_calling, CapabilityState::Unknown);
        assert_eq!(flash.availability, ModelAvailability::Available);

        let pro = &models[1];
        assert_eq!(pro.id, "deepseek-v4-pro");
        assert_eq!(pro.image_support(), ImageSupport::Unsupported);
    }

    #[test]
    fn parses_openai_codex_models_response_preserving_unknown_fields() {
        let raw = br#"{
            "models": [
                {
                    "slug": "gpt-6.2-astra",
                    "display_name": "GPT-6.2-Astra",
                    "visibility": "list",
                    "supported_in_api": true,
                    "priority": 2,
                    "context_window": 272000,
                    "max_context_window": 872000,
                    "effective_context_window_percent": 95,
                    "auto_compact_token_limit": 240000,
                    "default_reasoning_level": "low",
                    "supported_reasoning_levels": [
                        {"effort": "low", "description": "Fast"},
                        {"effort": "medium", "description": "Balanced"},
                        {"effort": "high", "description": "Deep"}
                    ],
                    "input_modalities": ["text", "image"],
                    "supports_parallel_tool_calls": true,
                    "unknown_codex_flag": 42
                },
                {
                    "slug": "gpt-6.2-sol",
                    "display_name": "GPT-6.2-Sol",
                    "visibility": "list",
                    "supported_in_api": true,
                    "priority": 1,
                    "context_window": 500000,
                    "default_reasoning_level": "low",
                    "supported_reasoning_levels": [{"effort": "low", "description": ""}],
                    "input_modalities": ["text", "image"]
                },
                {
                    "slug": "codex-auto-review",
                    "display_name": "Codex Auto Review",
                    "visibility": "hide",
                    "supported_in_api": true,
                    "priority": 10,
                    "context_window": 272000
                }
            ]
        }"#;
        let models = parse_openai_catalog(raw).unwrap();
        assert_eq!(models.len(), 3);
        // Sorted by priority: gpt-6.2-sol (1), gpt-6.2-astra (2), codex-auto-review (10).
        assert_eq!(models[0].id, "gpt-6.2-sol");
        assert_eq!(models[0].context_window_tokens, Some(500_000));
        assert_eq!(models[0].effective_context_window_tokens, None);
        assert_eq!(models[0].max_output_tokens, None);

        assert_eq!(models[1].id, "gpt-6.2-astra");
        assert_eq!(models[1].context_window_tokens, Some(272_000));
        assert_eq!(models[1].effective_context_window_percent, Some(95));
        assert_eq!(models[1].effective_context_window_tokens, Some(258_400));
        assert_eq!(models[1].auto_compact_token_limit, Some(240_000));
        assert_eq!(models[1].tool_calling, CapabilityState::Supported);
        assert_eq!(
            models[1].reasoning_efforts.as_deref(),
            Some(&["low".to_owned(), "medium".to_owned(), "high".to_owned()][..])
        );

        assert_eq!(models[2].id, "codex-auto-review");
        assert_eq!(models[2].availability, ModelAvailability::Hidden);
        // Omitted input_modalities stays None (never fabricated).
        assert_eq!(models[2].input_modalities, None);
    }

    #[test]
    fn partial_provider_metadata_falls_back_per_field_without_discarding_entry() {
        // Provider returns only id + input_modalities for a model with no context_window.
        let partial = CatalogModelEntry {
            provider: "deepseek".to_owned(),
            id: "deepseek-partial-vision".to_owned(),
            display_name: Some("Partial Vision".to_owned()),
            description: None,
            owned_by: Some("deepseek".to_owned()),
            context_window_tokens: None,
            max_context_window_tokens: None,
            effective_context_window_tokens: None,
            effective_context_window_percent: None,
            auto_compact_token_limit: None,
            max_output_tokens: None,
            input_modalities: Some(vec!["text".to_owned(), "image".to_owned()]),
            output_modalities: None,
            tool_calling: CapabilityState::Unknown,
            reasoning_efforts: Some(vec!["low".to_owned(), "high".to_owned()]),
            default_reasoning_effort: Some("high".to_owned()),
            availability: ModelAvailability::Available,
            priority: None,
        };
        let caps = merge_capabilities(
            "deepseek",
            "deepseek-partial-vision",
            None,
            None,
            Some(&partial),
            Some(ContextWindowSource::Provider),
            Some(12345),
        );
        // Context window falls back conservatively, but vision & reasoning efforts are preserved!
        assert_eq!(caps.context_window_tokens, CONSERVATIVE_FALLBACK_WINDOW);
        assert_eq!(
            caps.window_source,
            ContextWindowSource::FallbackConservative
        );
        assert_eq!(caps.metadata_source, ContextWindowSource::Provider);
        assert_eq!(caps.image_support, ImageSupport::Supported);
        assert_eq!(caps.display_name.as_deref(), Some("Partial Vision"));
        assert_eq!(
            caps.reasoning_efforts.as_deref(),
            Some(&["low".to_owned(), "high".to_owned()][..])
        );
    }

    #[test]
    fn cache_round_trips_and_never_stores_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let scope = hash_scope("deepseek", "sk-super-secret-key-999");
        assert!(!scope.contains("sk-"));
        let cache = ProviderCatalogCache {
            version: CACHE_FORMAT_VERSION,
            provider: "deepseek".to_owned(),
            endpoint: "https://api.deepseek.com/models".to_owned(),
            auth_scope: scope.clone(),
            source: "provider_api".to_owned(),
            fetched_at_ms: 1_700_000_000_000,
            etag: Some("W/\"abc\"".to_owned()),
            last_refresh_attempt_ms: 1_700_000_000_000,
            consecutive_failures: 0,
            last_refresh_error: None,
            models: vec![builtin_model_entry("deepseek", "deepseek-flash").unwrap()],
        };
        save_cache(dir.path(), &cache).unwrap();
        let raw_text = std::fs::read_to_string(cache_path(dir.path(), "deepseek")).unwrap();
        assert!(!raw_text.contains("sk-super-secret"));
        match load_cache_raw(dir.path(), "deepseek") {
            CacheLoad::Loaded(loaded) => assert_eq!(loaded, cache),
            other => panic!(
                "unexpected load result: {}",
                match other {
                    CacheLoad::Missing => "missing".to_owned(),
                    CacheLoad::Corrupted(e) => e,
                    CacheLoad::Loaded(_) => unreachable!(),
                }
            ),
        }
    }
}
