use anyhow::{Context, Result, bail};
use cap_std::{ambient_authority, fs::Dir};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Component, Path},
};

pub struct Docs {
    dir: Dir,
    allow_write: bool,
}
impl Docs {
    pub fn open(path: &Path, allow_write: bool) -> Result<Self> {
        Ok(Self {
            dir: Dir::open_ambient_dir(path, ambient_authority())?,
            allow_write,
        })
    }
    pub fn execute(&self, name: &str, args: &str) -> Result<String> {
        let v: Value = serde_json::from_str(args)?;
        let path = v["path"].as_str().unwrap_or(".");
        if Path::new(path)
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            bail!("path must stay within documents");
        }
        match name {
            "read_doc" => {
                let f = self.dir.open(path)?;
                let mut s = String::new();
                f.take(65537).read_to_string(&mut s)?;
                if s.len() > 65536 {
                    bail!("file too large");
                }
                Ok(s)
            }
            "list_docs" => {
                let mut entries = Vec::new();
                for entry in self.dir.open_dir(path)?.entries()? {
                    let entry = entry?;
                    entries.push(entry.file_name().to_string_lossy().into_owned());
                    if entries.len() > 200 {
                        bail!("too many directory entries");
                    }
                }
                entries.sort();
                Ok(entries.join("\n"))
            }
            "search_docs" => {
                let query = v["query"].as_str().context("query is required")?;
                if query.is_empty() || query.len() > 256 {
                    bail!("invalid query");
                }
                let dir = self.dir.open_dir(path)?;
                let mut results = Vec::new();
                let mut scanned = 0;
                for entry in dir.entries()? {
                    let entry = entry?;
                    scanned += 1;
                    if scanned > 200 {
                        bail!("too many directory entries");
                    }
                    if !entry.file_type()?.is_file() {
                        continue;
                    }
                    let name = entry.file_name();
                    let mut text = String::new();
                    if dir
                        .open(&name)?
                        .take(65537)
                        .read_to_string(&mut text)
                        .is_err()
                        || text.len() > 65536
                    {
                        continue;
                    }
                    for (line, content) in text.lines().enumerate() {
                        if content.contains(query) {
                            results.push(format!(
                                "{}:{}: {}",
                                name.to_string_lossy(),
                                line + 1,
                                content.chars().take(300).collect::<String>()
                            ));
                            if results.len() >= 50 {
                                return Ok(results.join("\n"));
                            }
                        }
                    }
                }
                Ok(results.join("\n"))
            }
            "write_doc" => {
                if !self.allow_write {
                    bail!("writing is disabled; enable allow_write in configuration");
                }
                let content = v["content"].as_str().context("content is required")?;
                if content.len() > 65536 {
                    bail!("content too large");
                }
                // Create only: never silently overwrite an existing document.
                let mut f = self.dir.open_with(
                    path,
                    cap_std::fs::OpenOptions::new().write(true).create_new(true),
                )?;
                f.write_all(content.as_bytes())?;
                f.sync_all()?;
                Ok("created".into())
            }
            _ => bail!("unknown tool"),
        }
    }
}
pub fn definitions() -> Value {
    json!([
     {"type":"function","function":{"name":"list_docs","description":"List files in the authorized document directory","parameters":{"type":"object","properties":{"path":{"type":"string"}}}}},
     {"type":"function","function":{"name":"read_doc","description":"Read a UTF-8 document in the authorized directory","parameters":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}}},
     {"type":"function","function":{"name":"search_docs","description":"Search literal text in files in one authorized directory","parameters":{"type":"object","properties":{"path":{"type":"string"},"query":{"type":"string"}},"required":["query"]}}},
     {"type":"function","function":{"name":"write_doc","description":"Create a new document if explicitly enabled; never overwrite","parameters":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}}}
    ])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn confinement() {
        let d = tempfile::tempdir().unwrap();
        let docs = Docs::open(d.path(), false).unwrap();
        assert!(
            docs.execute("read_doc", r#"{"path":"../etc/passwd"}"#)
                .is_err()
        );
        assert!(
            docs.execute("read_doc", r#"{"path":"/etc/passwd"}"#)
                .is_err()
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/passwd", d.path().join("escape")).unwrap();
            assert!(docs.execute("read_doc", r#"{"path":"escape"}"#).is_err());
        }
    }
}
