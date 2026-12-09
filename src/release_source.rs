//! Release endpoint selection is independent of model and service settings.

use crate::{config, i18n::tr};
use anyhow::{Context, Result, bail};
use reqwest::Url;

pub const DEFAULT_API: &str = "https://api.github.com/repos/kenwaytis/nico-agents";
pub const DEFAULT_DOWNLOAD: &str = "https://github.com/kenwaytis/nico-agents/releases/download";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Api,
    Download,
}

impl Source {
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "update.api_url" => Some(Self::Api),
            "update.download_url" => Some(Self::Download),
            _ => None,
        }
    }

    pub const fn field(self) -> &'static str {
        match self {
            Self::Api => "api_url",
            Self::Download => "download_url",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Api => "update.api_url",
            Self::Download => "update.download_url",
        }
    }

    /// `None` means the official default, not an explicitly selected endpoint.
    pub fn resolve(self, explicit: Option<Url>, data: &toml::Value) -> Result<Option<Url>> {
        if explicit.is_some() {
            return Ok(explicit);
        }
        let env = match self {
            Self::Api => "NICO_RELEASE_API",
            Self::Download => "NICO_RELEASE_DOWNLOAD",
        };
        if let Some(value) = std::env::var_os(env).filter(|value| !value.is_empty()) {
            let value = value.to_str().with_context(|| invalid_base(env))?;
            return base_url(value, env).map(Some);
        }
        let Some(section) = data.get("update") else {
            return Ok(None);
        };
        let section = section
            .as_table()
            .with_context(|| invalid_base(self.key()))?;
        section
            .get(self.field())
            .map(|value| base_url(value.as_str().unwrap_or_default(), self.key()))
            .transpose()
    }

    pub fn effective(self) -> Result<String> {
        let (_, data) = config::load_document()?;
        Ok(self.display_base(self.resolve(None, &data)?.as_ref()))
    }

    pub fn display_base(self, custom: Option<&Url>) -> String {
        custom.map_or_else(
            || match self {
                Self::Api => DEFAULT_API.to_owned(),
                Self::Download => DEFAULT_DOWNLOAD.to_owned(),
            },
            |url| url.as_str().trim_end_matches('/').to_owned(),
        )
    }
}

fn invalid_base(origin: &str) -> String {
    tr("update.err.base_url", &[("origin", &origin)])
}

pub fn base_url(value: &str, origin: &str) -> Result<Url> {
    let value = value.trim();
    let authority = value
        .split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or_default());
    if authority.is_none_or(|host| host.is_empty() || host.contains('@'))
        || value.chars().any(char::is_whitespace)
    {
        bail!("{}", invalid_base(origin));
    }
    let url = http_url(value.trim_end_matches('/')).with_context(|| invalid_base(origin))?;
    if url.query().is_some() || url.fragment().is_some() || value.contains('\\') {
        bail!("{}", invalid_base(origin));
    }
    Ok(url)
}

pub fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && !value.chars().any(char::is_control))
    .then_some(url)
}

pub fn mirror_url(prefix: &str) -> Result<Url> {
    let prefix = base_url(prefix, "--mirror")?;
    base_url(
        &format!(
            "{}/{DEFAULT_DOWNLOAD}",
            prefix.as_str().trim_end_matches('/')
        ),
        "--mirror",
    )
}

pub fn append(mut base: Url, segments: &[&str]) -> Url {
    // All bases are validated HTTP(S) URLs. Push path segments without
    // interpreting the nested `https://` path used by some proxy mirrors.
    base.path_segments_mut()
        .expect("an HTTP URL has path segments")
        .pop_if_empty()
        .extend(segments);
    base
}

/// Keep signed query parameters out of diagnostics.
pub fn visible_url(url: &Url) -> &str {
    url.as_str().split(['?', '#']).next().unwrap_or_default()
}
