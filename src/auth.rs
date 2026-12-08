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
    let base = match env::var_os("XDG_DATA_HOME") {
        Some(v) if Path::new(&v).is_absolute() => PathBuf::from(v),
        _ => PathBuf::from(env::var_os("HOME").context("HOME is not set")?).join(".local/share"),
    };
    Ok(base.join("nico-agents/credentials"))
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
    let dir = prepare()?;
    let key = rpassword::prompt_password("DeepSeek API key (input hidden): ")?;
    let key = key.trim();
    if key.is_empty() || key.len() > 1024 || key.contains(['\n', '\r']) {
        bail!("invalid key");
    }
    write_private(&dir, "deepseek.key", key.as_bytes())?;
    eprintln!("DeepSeek credential saved in private XDG data directory.");
    Ok(())
}
pub fn deepseek() -> Result<String> {
    if let Ok(key) = env::var("DEEPSEEK_API_KEY")
        && !key.trim().is_empty()
    {
        return Ok(key);
    }
    let dir = prepare()?;
    let key = fs::read_to_string(dir.join("deepseek.key"))
        .context("No DeepSeek key: run nico-agents auth deepseek or set DEEPSEEK_API_KEY")?;
    if key.trim().is_empty() {
        bail!("DeepSeek key is empty");
    }
    Ok(key.trim().to_owned())
}
pub fn ensure_separate(docs: &Path) -> Result<()> {
    ensure_separate_labeled(docs, "document directory")
}

/// Rejects a directory that overlaps the private credential store.
pub fn ensure_separate_labeled(path: &Path, what: &str) -> Result<()> {
    let secret = prepare()?;
    let path = path.canonicalize()?;
    if secret.starts_with(&path) || path.starts_with(&secret) {
        bail!("{what} must not overlap the credentials directory");
    }
    Ok(())
}
