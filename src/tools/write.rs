//! `write`: create a new UTF-8 text file without overwriting existing files.
//!
//! Intentionally differs from Pi's `write`: Nico's `write` creates new files only
//! (via atomic `O_CREAT | O_EXCL` / `OpenOptions::create_new(true)` so there is
//! no check-then-create race condition). Existing files should be modified with
//! `edit`, or rewritten explicitly with `bash`.

use super::{Store, ToolOutput, text_arg};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    fs::{self, OpenOptions},
    io::Write,
};

pub fn execute(store: &Store, args: &Value) -> Result<ToolOutput> {
    let raw_path = text_arg(args, "path")?;
    let content = text_arg(args, "content")?;
    let resolved = store.resolve_path(raw_path)?;
    store.check_writable_target(&resolved, raw_path)?;

    if let Some(parent) = resolved.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create parent directory for `{raw_path}`"))?;
    }

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = match options.open(&resolved) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            bail!(
                "file `{raw_path}` already exists; `write` only creates new files. Use `edit` to modify existing files, or `bash` if a full rewrite is needed."
            );
        }
        Err(error) => {
            return Err(error).with_context(|| format!("cannot create `{raw_path}`"));
        }
    };

    let write_result = (|| -> Result<()> {
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&resolved);
        return Err(error).with_context(|| format!("failed writing `{raw_path}`"));
    }

    store.remember_file(&resolved, content);
    Ok(ToolOutput::text(format!(
        "Created {raw_path} ({} bytes).",
        content.len()
    )))
}
