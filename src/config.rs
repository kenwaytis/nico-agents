use anyhow::{Context, Result, bail};
use std::{env, path::PathBuf};

pub const DEFAULT_DEEPSEEK_BASE: &str = "https://api.deepseek.com";
pub const DEFAULT_OPENAI_BASE: &str = "https://chatgpt.com/backend-api";
pub const DEFAULT_OPENAI_AUTH_BASE: &str = "https://auth.openai.com";

pub struct Config {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub timeout: u64,
    pub home: PathBuf,
    pub docs: PathBuf,
    pub deepseek_base: String,
    pub openai_base: String,
    pub openai_auth_base: String,
}

pub fn endpoint(value: Option<String>, default: &str) -> Result<String> {
    let value = value.unwrap_or_else(|| default.to_owned());
    let url = reqwest::Url::parse(&value).context("invalid endpoint URL")?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("endpoint must be an absolute http(s) URL");
    }
    Ok(value.trim_end_matches('/').to_owned())
}

impl Config {
    pub fn load() -> Result<Self> {
        let config_base = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| {
                PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".config")
            });
        let path = env::var_os("NICO_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| config_base.join("nico-agents/config.toml"));
        let data = match std::fs::read_to_string(path) {
            Ok(s) => s.parse::<toml::Value>().context("invalid Nico config")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                toml::Value::Table(Default::default())
            }
            Err(e) => return Err(e.into()),
        };
        let get = |env_name: &str, field: &str| {
            env::var(env_name)
                .ok()
                .or_else(|| data.get(field).and_then(|v| v.as_str()).map(str::to_owned))
        };
        let provider = get("NICO_PROVIDER", "provider").unwrap_or_else(|| "deepseek".into());
        if !matches!(provider.as_str(), "deepseek" | "openai") {
            bail!("provider must be deepseek or openai");
        }
        let model = get("NICO_MODEL", "model")
            .or_else(|| {
                if provider == "deepseek" {
                    env::var("DEEPSEEK_MODEL")
                        .ok()
                        .or(Some("deepseek-chat".into()))
                } else {
                    None
                }
            })
            .context("OpenAI requires a model (config `model` or NICO_MODEL)")?;
        let effort =
            get("NICO_REASONING_EFFORT", "reasoning_effort").unwrap_or_else(|| "medium".into());
        let timeout = env::var("NICO_TIMEOUT_SECS")
            .ok()
            .map(|v| v.parse())
            .transpose()?
            .or_else(|| {
                data.get("timeout_secs")
                    .and_then(|v| v.as_integer())
                    .and_then(|v| u64::try_from(v).ok())
            })
            .unwrap_or(120);
        if !(5..=600).contains(&timeout) {
            bail!("timeout must be 5..600 seconds");
        }
        Ok(Self {
            provider,
            model,
            effort,
            timeout,
            home: get("NICO_HOME", "home")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(".nico")),
            docs: get("NICO_DOCS", "docs")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("docs")),
            deepseek_base: endpoint(
                get("NICO_DEEPSEEK_BASE", "deepseek_base"),
                DEFAULT_DEEPSEEK_BASE,
            )?,
            openai_base: endpoint(get("NICO_OPENAI_BASE", "openai_base"), DEFAULT_OPENAI_BASE)?,
            openai_auth_base: endpoint(
                get("NICO_OPENAI_AUTH_BASE", "openai_auth_base"),
                DEFAULT_OPENAI_AUTH_BASE,
            )?,
        })
    }
}
