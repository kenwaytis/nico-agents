use crate::i18n::{Lang, t, tr};
use anyhow::{Context, Result, bail};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    env,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub fn directory() -> Result<PathBuf> {
    crate::paths::credentials_dir()
}
pub fn prepare() -> Result<PathBuf> {
    let dir = directory()?;
    fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    Ok(dir.canonicalize()?)
}

/// Atomically replaces `name` inside `dir`, syncing both file and directory.
pub fn write_private(dir: &Path, name: &str, value: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let temp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut file = options.open(&temp).context("cannot create private file")?;
    let result = (|| -> Result<()> {
        file.write_all(value)?;
        file.sync_all()?;
        fs::rename(&temp, dir.join(name))?;
        // Directory syncing keeps the rename durable on Unix; Windows cannot
        // open a directory handle this way and does not need it.
        #[cfg(unix)]
        fs::File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub fn save(name: &str, value: &[u8]) -> Result<()> {
    if !matches!(
        name,
        "ilink.json" | "ilink-state.json" | "openai.json" | "openai.lock" | "ilink.lock"
    ) {
        bail!("invalid credential name");
    }
    write_private(&prepare()?, name, value)
}

pub fn set_deepseek() -> Result<()> {
    let key = rpassword::prompt_password(t("auth.deepseek.prompt"))?;
    save_deepseek(&key)?;
    eprintln!("{}", t("auth.deepseek.saved"));
    Ok(())
}

/// Validates and stores a DeepSeek key (used by `auth` and by `setup`).
pub fn save_deepseek(key: &str) -> Result<()> {
    let key = key.trim();
    if !deepseek_key_usable(key) {
        bail!("{}", t("auth.deepseek.invalid"));
    }
    write_private(&prepare()?, "deepseek.key", key.as_bytes())
}

/// A locally usable Bearer token. Only the API can verify authentication.
pub(crate) fn deepseek_key_usable(key: &str) -> bool {
    !key.is_empty() && key.len() <= 1024 && key.bytes().all(|b| b.is_ascii_graphic())
}

/// True when a DeepSeek key is available from the environment or the store.
pub fn deepseek_present() -> bool {
    deepseek().is_ok()
}

/// True when a stored OpenAI credential can still be refreshed or used.
pub fn openai_present() -> bool {
    credential_json("openai.json").is_some_and(|value| {
        value["refresh_token"]
            .as_str()
            .is_some_and(|token| !token.is_empty())
            || value["access_token"]
                .as_str()
                .is_some_and(|token| !token.is_empty())
    })
}

/// What is known about the model credential for one provider.
///
/// This is deliberately weaker than "authenticated": a stored key can only be
/// *proved* by using it, and `status` does not call the network. An access token
/// with a readable expiry is the one case where the file itself carries evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelCredential {
    /// Nothing stored: a request will fail with an authentication error.
    Missing,
    /// A key exists; whether it is accepted is unknown until it is used.
    Stored,
    /// An access token with an expiry that has not passed.
    AccessToken { expires_in_secs: u64 },
    /// An expired access token plus a refresh token: the next request refreshes.
    RefreshOnUse,
    /// Tokens exist but cannot be refreshed; only `nico auth <provider>` helps.
    Reauthorize,
}

impl ModelCredential {
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }
    pub fn needs_login(&self) -> bool {
        matches!(self, Self::Missing | Self::Reauthorize)
    }
    /// One line for `status`/`doctor`; never contains any part of the secret.
    pub fn describe(&self) -> String {
        self.describe_in(crate::i18n::current())
    }

    /// English-only description for machine-stable `doctor --json` output.
    pub fn describe_en(&self) -> String {
        self.describe_in(Lang::En)
    }

    fn describe_in(&self, lang: Lang) -> String {
        match self {
            Self::Missing => crate::i18n::t_in(lang, "auth.cred.missing"),
            Self::Stored => crate::i18n::t_in(lang, "auth.cred.stored"),
            Self::AccessToken { expires_in_secs } => crate::i18n::tr_in(
                lang,
                "auth.cred.access_valid",
                &[("duration", &human_secs(*expires_in_secs))],
            ),
            Self::RefreshOnUse => crate::i18n::t_in(lang, "auth.cred.refresh_on_use"),
            Self::Reauthorize => crate::i18n::t_in(lang, "auth.cred.reauthorize"),
        }
    }
}

fn human_secs(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60)
    } else if seconds >= 60 {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

/// Inspects the stored credential for `provider` without using it.
pub fn model_credential(provider: &str) -> ModelCredential {
    match provider {
        "deepseek" => {
            if deepseek_present() {
                ModelCredential::Stored
            } else {
                ModelCredential::Missing
            }
        }
        "openai" => match credential_json("openai.json") {
            Some(value) => {
                if value["reauth_required"].as_bool() == Some(true) {
                    return ModelCredential::Reauthorize;
                }
                let now = crate::openai::now_ms();
                let expiry = value["access_token"]
                    .as_str()
                    .and_then(crate::openai::jwt_expiry_ms)
                    .or_else(|| value["expires_at"].as_u64())
                    .unwrap_or(0);
                let refreshable = value["refresh_token"]
                    .as_str()
                    .is_some_and(|token| !token.is_empty());
                // A minute of margin, matching the refresh margin in `openai`.
                if expiry > now + 60_000 {
                    ModelCredential::AccessToken {
                        expires_in_secs: (expiry - now) / 1000,
                    }
                } else if refreshable {
                    ModelCredential::RefreshOnUse
                } else if value["access_token"]
                    .as_str()
                    .is_some_and(|t| !t.is_empty())
                {
                    ModelCredential::Reauthorize
                } else {
                    ModelCredential::Missing
                }
            }
            None => ModelCredential::Missing,
        },
        _ => ModelCredential::Missing,
    }
}

/// True when the WeChat credential has a bot token and a bound owner.
pub fn ilink_present() -> bool {
    credential_json("ilink.json").is_some_and(|value| {
        value["bot_token"]
            .as_str()
            .is_some_and(|token| !token.is_empty())
            && value["ilink_user_id"]
                .as_str()
                .is_some_and(|owner| !owner.is_empty())
    })
}

/// The bound owner id, if any. Never printed: it identifies a person.
pub fn ilink_owner() -> Option<String> {
    credential_json("ilink.json")?
        .get("ilink_user_id")?
        .as_str()
        .filter(|owner| !owner.is_empty())
        .map(str::to_owned)
}

fn read_credential(name: &str) -> Option<Vec<u8>> {
    std::fs::read(directory().ok()?.join(name)).ok()
}

fn credential_json(name: &str) -> Option<serde_json::Value> {
    serde_json::from_slice(&read_credential(name)?).ok()
}

pub fn deepseek() -> Result<String> {
    if let Ok(key) = env::var("DEEPSEEK_API_KEY")
        && !key.trim().is_empty()
    {
        if !deepseek_key_usable(key.trim()) {
            bail!("{}", t("auth.deepseek.invalid"));
        }
        return Ok(key.trim().to_owned());
    }
    let key = fs::read_to_string(directory()?.join("deepseek.key"))
        .with_context(|| t("auth.deepseek.missing"))?;
    if key.trim().is_empty() {
        bail!("{}", t("auth.deepseek.empty"));
    }
    if !deepseek_key_usable(key.trim()) {
        bail!("{}", t("auth.deepseek.invalid"));
    }
    Ok(key.trim().to_owned())
}
pub fn ensure_separate(docs: &Path) -> Result<()> {
    ensure_separate_labeled(docs, &t("auth.doc_dir_label"))
}

/// Rejects a directory that overlaps the private credential store.
pub fn ensure_separate_labeled(path: &Path, what: &str) -> Result<()> {
    let secret = prepare()?;
    let path = path.canonicalize()?;
    if secret.starts_with(&path) || path.starts_with(&secret) {
        bail!("{}", tr("auth.overlap_err", &[("what", &what)]));
    }
    Ok(())
}
