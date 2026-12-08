use anyhow::{Context, Result, bail};
use fs2::FileExt;
use serde_json::Value;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub struct Session(PathBuf, std::fs::File);
impl Session {
    pub fn open(home: &Path, id: &str) -> Result<Self> {
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            bail!("invalid session name");
        }
        let dir = home.join("sessions");
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let mut lock_options = OpenOptions::new();
        lock_options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        lock_options.mode(0o600);
        let lock = lock_options.open(dir.join(format!("{id}.lock")))?;
        lock.try_lock_exclusive()
            .context("session is already in use")?;
        Ok(Self(dir.join(format!("{id}.jsonl")), lock))
    }
    pub fn load(&self) -> Result<Vec<Value>> {
        let _held_lock = &self.1;
        let mut file = match fs::File::open(&self.0) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let len = file.metadata()?.len();
        let offset = len.saturating_sub(1024 * 1024);
        file.seek(SeekFrom::Start(offset))?;
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        if offset > 0 {
            reader.read_line(&mut line)?;
            line.clear();
        }
        let mut turns: Vec<Vec<Value>> = Vec::new();
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            if !line.ends_with('\n') {
                bail!("incomplete session tail; inspect and repair file before continuing");
            }
            let turn: Vec<Value> =
                serde_json::from_str(&line).context("malformed session record")?;
            turns.push(turn);
        }
        if turns.len() > 20 {
            turns.drain(..turns.len() - 20);
        }
        Ok(turns.into_iter().flatten().collect())
    }
    pub fn tool_event(&self, event: &Value) -> Result<()> {
        let path = self.0.with_extension("tools.jsonl");
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(path)?;
        #[cfg(unix)]
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        serde_json::to_writer(&mut file, event)?;
        file.write_all(b"\n")?;
        file.sync_data()?;
        Ok(())
    }
    pub fn append(&self, messages: &[Value]) -> Result<()> {
        let mut data = serde_json::to_vec(messages)?;
        data.push(b'\n');
        if data.len() > 512 * 1024 {
            bail!("turn exceeds session record limit");
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&self.0)?;
        #[cfg(unix)]
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(&data)?;
        file.sync_data()?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_lock_prevents_concurrent_open() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::open(d.path(), "one").unwrap();
        assert!(Session::open(d.path(), "one").is_err());
        drop(s);
        assert!(Session::open(d.path(), "one").is_ok());
    }
    #[test]
    fn persist_and_reject_torn_tail() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::open(d.path(), "abc").unwrap();
        s.append(&[serde_json::json!({"role":"user","content":"hi"})])
            .unwrap();
        assert_eq!(s.load().unwrap().len(), 1);
        OpenOptions::new()
            .append(true)
            .open(&s.0)
            .unwrap()
            .write_all(b"[")
            .unwrap();
        assert!(s.load().is_err());
        assert!(Session::open(d.path(), "../secret").is_err());
    }
}
