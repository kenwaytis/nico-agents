//! Generic document primitives over the workspace.
//!
//! The runtime provides only capabilities (list, read, write, edit, search,
//! move, delete) plus the policy that decides what may be touched. Meaning —
//! memory, knowledge, projects, skills — lives in the documents themselves.

use crate::{runtime, session};
use anyhow::{Context, Result, bail};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// Reserved top-level name: the read-only view of the conversation store.
pub const HISTORY: &str = "sessions";

const MAX_PATH_BYTES: usize = 512;
const MAX_PATH_DEPTH: usize = 32;
const MAX_COMPONENT_BYTES: usize = 255;
const LIST_LIMIT: usize = 200;
const LIST_RECURSIVE_LIMIT: usize = 400;
const LIST_MAX_DEPTH: usize = 4;
/// Bytes of a document a single read loads at most.
pub const READ_WINDOW_BYTES: usize = 256 * 1024;
const READ_DEFAULT_LINES: usize = 400;
const READ_MAX_LINES: usize = 5000;
/// Largest output one `read` returns, to keep one tool result inside the model
/// context window on its own.
pub const READ_OUTPUT_BYTES: usize = 32 * 1024;
/// Largest document this tool set will hold in memory for one operation.
pub const DOCUMENT_LIMIT_BYTES: usize = 256 * 1024;
const SEARCH_RESULT_LIMIT: usize = 50;
const SEARCH_FILE_LIMIT: usize = 500;
const SEARCH_FILE_BYTES: usize = 256 * 1024;
const SEARCH_SCAN_LIMIT: usize = 8 * 1024 * 1024;
const SEARCH_MAX_DEPTH: usize = 8;
const SEARCH_LINE_CHARS: usize = 240;
const SEARCH_OUTPUT_CHARS: usize = 32 * 1024;
const TEMP_PREFIX: &str = ".nico.tmp.";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Workspace,
    History,
}

/// Runtime policy for document access. Workspace documents cannot change it.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub allow_write: bool,
}

pub struct Store {
    root: Dir,
    history: Dir,
    policy: Policy,
    /// Digest of workspace documents read during this run, so a mutation built
    /// on a stale view cannot silently replace newer content.
    seen: Mutex<HashMap<String, String>>,
}

#[derive(Clone, Debug)]
struct Location {
    space: Space,
    path: String,
    parts: Vec<String>,
}

impl Location {
    fn display(&self) -> String {
        match self.space {
            Space::History => format!("{HISTORY}/{}", self.path),
            Space::Workspace if self.path.is_empty() => ".".to_owned(),
            Space::Workspace => self.path.clone(),
        }
    }
}

fn is_history(parts: &[String]) -> bool {
    parts.first().is_some_and(|part| part == HISTORY)
}

fn is_temp(name: &str) -> bool {
    name.starts_with(TEMP_PREFIX)
}

/// Splits and validates a workspace-relative path.
fn normalize(raw: &str) -> Result<Vec<String>> {
    if raw.starts_with('/') {
        bail!("paths are relative to the workspace root; `{raw}` is absolute");
    }
    if raw.len() > MAX_PATH_BYTES {
        bail!("path is longer than {MAX_PATH_BYTES} bytes");
    }
    if raw.contains('\0') {
        bail!("path contains a NUL byte");
    }
    let mut parts = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => continue,
            ".." => bail!("paths must stay inside the workspace: `..` is not allowed"),
            part => {
                if part.len() > MAX_COMPONENT_BYTES {
                    bail!("path component is longer than {MAX_COMPONENT_BYTES} bytes");
                }
                parts.push(part.to_owned());
            }
        }
    }
    if parts.len() > MAX_PATH_DEPTH {
        bail!("path is deeper than {MAX_PATH_DEPTH} components");
    }
    Ok(parts)
}

fn locate(raw: &str) -> Result<Location> {
    let parts = normalize(raw)?;
    if is_history(&parts) {
        let rest = parts[1..].to_vec();
        if rest.len() > 1 {
            bail!("{HISTORY}/ contains files only; it has no subdirectories");
        }
        return Ok(Location {
            space: Space::History,
            path: rest.join("/"),
            parts: rest,
        });
    }
    Ok(Location {
        space: Space::Workspace,
        path: parts.join("/"),
        parts,
    })
}

fn arg<'a>(args: &'a Value, name: &str) -> Result<&'a Value> {
    args.get(name)
        .with_context(|| format!("missing required argument `{name}`"))
}

fn text_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str> {
    arg(args, name)?
        .as_str()
        .with_context(|| format!("argument `{name}` must be a string"))
}

fn optional_text<'a>(args: &'a Value, name: &str) -> Result<Option<&'a str>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(Some)
            .with_context(|| format!("argument `{name}` must be a string")),
    }
}

fn optional_bool(args: &Value, name: &str) -> Result<Option<bool>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_bool()
            .map(Some)
            .with_context(|| format!("argument `{name}` must be a boolean")),
    }
}

fn optional_index(args: &Value, name: &str) -> Result<Option<usize>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(number) => Ok(Some(usize::try_from(number)?)),
            None => bail!("argument `{name}` must be a non-negative integer"),
        },
    }
}

/// True when any component of `path` is a symlink.
fn symlink_component(dir: &Dir, path: &str) -> Result<Option<String>> {
    let mut prefix = String::new();
    for part in path.split('/') {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        match dir.symlink_metadata(&prefix) {
            Ok(meta) if meta.file_type().is_symlink() => return Ok(Some(prefix)),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(None)
}

impl Store {
    pub fn open(workspace: &Path, sessions: &Path, policy: Policy) -> Result<Self> {
        session::ensure_root(sessions)?;
        Ok(Self {
            root: Dir::open_ambient_dir(workspace, ambient_authority())
                .with_context(|| format!("cannot open the workspace {}", workspace.display()))?,
            history: Dir::open_ambient_dir(sessions, ambient_authority()).with_context(|| {
                format!("cannot open the session directory {}", sessions.display())
            })?,
            policy,
            seen: Mutex::new(HashMap::new()),
        })
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn remember(&self, loc: &Location, text: &str) {
        self.seen().insert(loc.path.clone(), runtime::digest(text));
    }

    fn forget_seen(&self, loc: &Location) {
        self.seen().remove(&loc.path);
    }

    /// Records a document the run already saw outside a tool call, such as a
    /// core document injected into the system prompt.
    pub fn remember_digest(&self, path: &str, digest: &str) {
        self.seen().insert(path.to_owned(), digest.to_owned());
    }

    /// Refuses to mutate a document that changed after this run read it.
    ///
    /// This is the logical counterpart of atomic writes: two writers (Awake, a
    /// Dreaming run, another process) may each hold a read of the same document;
    /// only the one whose view is still current may replace it.
    fn ensure_current(&self, loc: &Location, current: &str) -> Result<()> {
        let Some(expected) = self.seen().get(&loc.path).cloned() else {
            return Ok(());
        };
        if runtime::digest(current) != expected {
            bail!(
                "`{}` changed since you read it in this run; read it again before changing it",
                loc.display()
            );
        }
        Ok(())
    }

    pub fn execute(&self, name: &str, arguments: &str) -> Result<String> {
        let args: Value =
            serde_json::from_str(arguments).context("tool arguments must be a JSON object")?;
        if !args.is_object() {
            bail!("tool arguments must be a JSON object");
        }
        match name {
            "list" => self.list(&args),
            "read" => self.read(&args),
            "write" => self.write(&args),
            "edit" => self.edit(&args),
            "search" => self.search(&args),
            "move" => self.rename(&args),
            "delete" => self.delete(&args),
            other => bail!("unknown tool `{other}`"),
        }
    }

    fn dir(&self, space: Space) -> &Dir {
        match space {
            Space::Workspace => &self.root,
            Space::History => &self.history,
        }
    }

    /// Rejects every write that the runtime policy forbids.
    fn writable(&self, loc: &Location) -> Result<()> {
        if loc.space == Space::History {
            bail!("{HISTORY}/ is read-only conversation history");
        }
        if !self.policy.allow_write {
            bail!("workspace writes are disabled by configuration");
        }
        if loc.parts.is_empty() {
            bail!("this operation needs a document path, not the workspace root");
        }
        if crate::workspace::is_protected(&loc.parts[0]) {
            bail!(
                "{} is owned by the user and is read-only for the agent",
                loc.parts[0]
            );
        }
        if let Some(name) = loc.parts.iter().find(|part| is_temp(part)) {
            bail!("`{name}` is a reserved temporary name");
        }
        Ok(())
    }

    fn ensure_target_is_document(&self, loc: &Location) -> Result<()> {
        if let Some(link) = symlink_component(self.dir(loc.space), &loc.path)? {
            bail!("refusing to write through the symlink `{link}`");
        }
        Ok(())
    }

    /// Loads a document, reporting the full size when only a prefix was read.
    fn load(&self, loc: &Location, limit: usize) -> Result<(String, u64)> {
        if loc.path.is_empty() {
            bail!(
                "`{}` is the workspace root; give a document path",
                loc.display()
            );
        }
        let dir = self.dir(loc.space);
        let file = dir.open(&loc.path).with_context(|| {
            format!(
                "cannot read `{}` (no such document or not readable)",
                loc.display()
            )
        })?;
        let meta = file.metadata()?;
        if meta.is_dir() {
            bail!("`{}` is a directory; use list", loc.display());
        }
        let mut buffer = Vec::new();
        file.take(limit as u64 + 1).read_to_end(&mut buffer)?;
        if buffer.len() > limit {
            buffer.truncate(limit);
        }
        Ok((String::from_utf8_lossy(&buffer).into_owned(), meta.len()))
    }

    fn atomic_write(&self, loc: &Location, content: &str) -> Result<()> {
        let dir = self.dir(loc.space);
        let (parent, name) = match loc.path.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None => ("", loc.path.as_str()),
        };
        if name.is_empty() || is_temp(name) {
            bail!("invalid document name");
        }
        match dir.symlink_metadata(&loc.path) {
            Ok(meta) if meta.is_dir() => {
                bail!("`{}` is a directory, not a document", loc.display())
            }
            _ => {}
        }
        self.ensure_target_is_document(loc)?;
        let parent_dir = if parent.is_empty() {
            dir.try_clone()?
        } else {
            dir.create_dir_all(parent)
                .with_context(|| format!("cannot create the parent of `{}`", loc.display()))?;
            dir.open_dir(parent)?
        };
        let temp = format!(
            "{TEMP_PREFIX}{}.{}",
            std::process::id(),
            TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let result = (|| -> Result<()> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use cap_std::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = parent_dir.open_with(&temp, &options).with_context(|| {
                format!("cannot create a temporary document for `{}`", loc.display())
            })?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            parent_dir
                .rename(&temp, &parent_dir, name)
                .with_context(|| format!("cannot replace `{}`", loc.display()))?;
            // Make the rename durable; a lost directory entry would look like data loss.
            let _ = parent_dir.try_clone()?.into_std_file().sync_all();
            Ok(())
        })();
        if result.is_err() {
            let _ = parent_dir.remove_file(&temp);
        }
        result
    }

    fn list(&self, args: &Value) -> Result<String> {
        let loc = locate(optional_text(args, "path")?.unwrap_or("."))?;
        let recursive = optional_bool(args, "recursive")?.unwrap_or(false);
        match loc.space {
            Space::History => self.list_history(&loc),
            Space::Workspace => {
                let dir = if loc.path.is_empty() {
                    self.root.try_clone()?
                } else {
                    self.root.open_dir(&loc.path).with_context(|| {
                        format!("cannot list `{}` (not a directory?)", loc.display())
                    })?
                };
                let mut rows = Vec::new();
                if loc.path.is_empty() {
                    rows.push(format!("{HISTORY}/  (read-only conversation history)"));
                }
                self.walk_list(&dir, &loc.path, 0, recursive, &mut rows)?;
                if rows.is_empty() {
                    return Ok(format!("`{}` is empty", loc.display()));
                }
                Ok(rows.join("\n"))
            }
        }
    }

    fn walk_list(
        &self,
        dir: &Dir,
        prefix: &str,
        depth: usize,
        recursive: bool,
        rows: &mut Vec<String>,
    ) -> Result<()> {
        let limit = if recursive {
            LIST_RECURSIVE_LIMIT
        } else {
            LIST_LIMIT
        };
        let mut entries = Vec::new();
        for entry in dir.entries()? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_temp(&name) || (prefix.is_empty() && name == HISTORY) {
                continue;
            }
            let file_type = entry.file_type()?;
            let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            entries.push((name, file_type.is_dir(), size));
        }
        entries.sort();
        for (name, is_dir, size) in entries {
            if rows.len() >= limit {
                rows.push(format!("[list truncated at {limit} entries]"));
                return Ok(());
            }
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if is_dir {
                rows.push(format!("{path}/"));
            } else {
                rows.push(format!("{path}  {size} B"));
            }
            if is_dir && recursive && depth < LIST_MAX_DEPTH {
                let child = dir.open_dir(&name)?;
                self.walk_list(&child, &path, depth + 1, recursive, rows)?;
            }
        }
        Ok(())
    }

    fn list_history(&self, loc: &Location) -> Result<String> {
        if !loc.path.is_empty() {
            bail!("`{}` is not a directory", loc.display());
        }
        let mut rows = Vec::new();
        for entry in self.history.entries()? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(session::is_record_file(&name) || session::is_tool_file(&name)) {
                continue;
            }
            let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            rows.push(format!("{HISTORY}/{name}  {size} B"));
        }
        rows.sort();
        if rows.is_empty() {
            bail!("no conversation records yet");
        }
        Ok(rows.join("\n"))
    }

    fn read(&self, args: &Value) -> Result<String> {
        let loc = locate(text_arg(args, "path")?)?;
        if loc.space == Space::History && loc.path.is_empty() {
            bail!("give a record path, for example {HISTORY}/<name>.jsonl");
        }
        if loc.space == Space::History
            && !(session::is_record_file(&loc.path) || session::is_tool_file(&loc.path))
        {
            bail!("`{}` is not a conversation record", loc.display());
        }
        let offset = optional_index(args, "offset")?.unwrap_or(1);
        let limit = optional_index(args, "limit")?
            .unwrap_or(READ_DEFAULT_LINES)
            .min(READ_MAX_LINES);
        if offset == 0 {
            bail!("`offset` is 1-based; use 1 to start at the first line");
        }
        if limit == 0 {
            bail!("`limit` must be at least 1 line");
        }
        let (text, total) = self.load(&loc, READ_WINDOW_BYTES)?;
        if loc.space == Space::Workspace && total <= READ_WINDOW_BYTES as u64 {
            self.remember(&loc, &text);
        }
        let lines: Vec<String> = match loc.space {
            Space::Workspace => text.lines().map(str::to_owned).collect(),
            Space::History => session::view(&text, SEARCH_LINE_CHARS),
        };
        if lines.is_empty() {
            return Ok(format!("`{}` is empty", loc.display()));
        }
        if offset > lines.len() {
            bail!(
                "`{}` has {} readable lines; offset {offset} is past the end",
                loc.display(),
                lines.len()
            );
        }
        // Bound one tool result so a single read cannot exhaust the context.
        let mut out = String::new();
        let mut index = offset - 1;
        let mut capped = false;
        let mut split_line = false;
        while index < lines.len() && index - (offset - 1) < limit {
            let line = &lines[index];
            let separator = usize::from(!out.is_empty());
            if out.len() + separator + line.len() > READ_OUTPUT_BYTES {
                if out.is_empty() {
                    let mut cut = READ_OUTPUT_BYTES.min(line.len());
                    while cut > 0 && !line.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    out.push_str(&line[..cut]);
                    index += 1;
                    split_line = true;
                }
                capped = true;
                break;
            }
            if separator == 1 {
                out.push('\n');
            }
            out.push_str(line);
            index += 1;
        }
        let mut notes = Vec::new();
        if capped {
            notes.push(format!(
                "output limited to {READ_OUTPUT_BYTES} bytes; use offset/limit{}",
                if split_line {
                    " (this document has very long lines)"
                } else {
                    ""
                }
            ));
        }
        if index < lines.len() {
            notes.push(format!(
                "lines {}-{} of {}; continue with offset={}",
                offset,
                index,
                lines.len(),
                index + 1
            ));
        }
        if total > READ_WINDOW_BYTES as u64 {
            notes.push(format!(
                "only the first {READ_WINDOW_BYTES} bytes of {total} are readable"
            ));
        }
        if !notes.is_empty() {
            out.push_str(&format!("\n[read: {}]", notes.join("; ")));
        }
        Ok(out)
    }

    fn write(&self, args: &Value) -> Result<String> {
        let loc = locate(text_arg(args, "path")?)?;
        self.writable(&loc)?;
        let content = text_arg(args, "content")?;
        if content.len() > DOCUMENT_LIMIT_BYTES {
            bail!(
                "content is {} bytes; a document may be at most {DOCUMENT_LIMIT_BYTES} bytes",
                content.len()
            );
        }
        let existed = self
            .dir(Space::Workspace)
            .symlink_metadata(&loc.path)
            .is_ok_and(|meta| meta.is_file());
        if existed {
            let (current, total) = self.load(&loc, DOCUMENT_LIMIT_BYTES)?;
            if total as usize <= DOCUMENT_LIMIT_BYTES {
                self.ensure_current(&loc, &current)?;
            }
        }
        self.atomic_write(&loc, content)?;
        self.remember(&loc, content);
        Ok(if existed {
            format!("replaced {} ({} bytes)", loc.display(), content.len())
        } else {
            format!("created {} ({} bytes)", loc.display(), content.len())
        })
    }

    fn edit(&self, args: &Value) -> Result<String> {
        let loc = locate(text_arg(args, "path")?)?;
        self.writable(&loc)?;
        let old = text_arg(args, "old")?;
        let new = text_arg(args, "new")?;
        if old.is_empty() {
            bail!("`old` must not be empty; use write to create or replace a document");
        }
        let (text, total) = self.load(&loc, DOCUMENT_LIMIT_BYTES)?;
        if total > DOCUMENT_LIMIT_BYTES as u64 {
            bail!(
                "`{}` is {total} bytes; edit works on documents up to {DOCUMENT_LIMIT_BYTES} bytes",
                loc.display()
            );
        }
        self.ensure_current(&loc, &text)?;
        let matches = text.matches(old).count();
        if matches == 0 {
            bail!(
                "`old` was not found in `{}`; read the document and copy the exact text",
                loc.display()
            );
        }
        if matches > 1 {
            bail!(
                "`old` appears {matches} times in `{}`; include more surrounding text to make it unique",
                loc.display()
            );
        }
        let next = text.replacen(old, new, 1);
        if next.len() > DOCUMENT_LIMIT_BYTES {
            bail!(
                "the edit would grow `{}` past {DOCUMENT_LIMIT_BYTES} bytes",
                loc.display()
            );
        }
        self.atomic_write(&loc, &next)?;
        self.remember(&loc, &next);
        Ok(format!("edited {}", loc.display()))
    }

    fn rename(&self, args: &Value) -> Result<String> {
        let from = locate(text_arg(args, "from")?)?;
        let to = locate(text_arg(args, "to")?)?;
        self.writable(&from)?;
        self.writable(&to)?;
        if from.path == to.path {
            bail!("`from` and `to` are the same document");
        }
        let dir = self.dir(Space::Workspace);
        let meta = dir
            .symlink_metadata(&from.path)
            .with_context(|| format!("`{}` does not exist", from.display()))?;
        if meta.file_type().is_symlink() {
            bail!("refusing to move the symlink `{}`", from.display());
        }
        if !meta.is_file() {
            bail!("`{}` is not a document file", from.display());
        }
        if dir.symlink_metadata(&to.path).is_ok() {
            bail!(
                "`{}` already exists; move refuses to overwrite it",
                to.display()
            );
        }
        self.ensure_target_is_document(&from)?;
        self.ensure_target_is_document(&to)?;
        if let Some((parent, _)) = to.path.rsplit_once('/') {
            dir.create_dir_all(parent)?;
        }
        dir.rename(&from.path, dir, &to.path)
            .with_context(|| format!("cannot move `{}`", from.display()))?;
        self.forget_seen(&from);
        self.forget_seen(&to);
        Ok(format!("moved {} -> {}", from.display(), to.display()))
    }

    fn delete(&self, args: &Value) -> Result<String> {
        let loc = locate(text_arg(args, "path")?)?;
        self.writable(&loc)?;
        self.ensure_target_is_document(&loc)?;
        let dir = self.dir(Space::Workspace);
        let meta = dir
            .symlink_metadata(&loc.path)
            .with_context(|| format!("`{}` does not exist", loc.display()))?;
        if meta.file_type().is_symlink() {
            bail!(
                "refusing to delete the symlink `{}`; delete the target document instead",
                loc.display()
            );
        }
        if meta.is_dir() {
            bail!(
                "`{}` is a directory; directories are never deleted recursively — delete its files one by one",
                loc.display()
            );
        }
        let (current, total) = self.load(&loc, DOCUMENT_LIMIT_BYTES)?;
        if total as usize <= DOCUMENT_LIMIT_BYTES {
            self.ensure_current(&loc, &current)?;
        }
        dir.remove_file(&loc.path)
            .with_context(|| format!("cannot delete `{}`", loc.display()))?;
        self.forget_seen(&loc);
        Ok(format!("deleted {}", loc.display()))
    }

    fn search(&self, args: &Value) -> Result<String> {
        let loc = locate(optional_text(args, "path")?.unwrap_or("."))?;
        let query = text_arg(args, "query")?;
        if query.trim().is_empty() {
            bail!("`query` must not be empty");
        }
        if query.chars().count() > 256 {
            bail!("`query` is longer than 256 characters");
        }
        let case_sensitive = optional_bool(args, "case_sensitive")?.unwrap_or(true);
        let needle = if case_sensitive {
            query.to_owned()
        } else {
            query.to_lowercase()
        };
        match loc.space {
            Space::Workspace => self.search_workspace(&loc, &needle, case_sensitive),
            Space::History => self.search_history(&loc, &needle, case_sensitive),
        }
    }

    fn search_workspace(
        &self,
        loc: &Location,
        needle: &str,
        case_sensitive: bool,
    ) -> Result<String> {
        if !loc.path.is_empty() {
            let meta = self
                .root
                .symlink_metadata(&loc.path)
                .with_context(|| format!("`{}` does not exist", loc.display()))?;
            if !meta.is_dir() {
                let (text, _) = self.load(loc, SEARCH_FILE_BYTES.min(READ_WINDOW_BYTES))?;
                return Ok(search_text(&loc.display(), &text, needle, case_sensitive).join("\n"));
            }
        }
        let mut results = Vec::new();
        let mut files = 0usize;
        let mut scanned = 0usize;
        let mut stopped = None;
        let mut queue = VecDeque::from([(loc.path.clone(), 0usize)]);
        'walk: while let Some((rel, depth)) = queue.pop_front() {
            let dir = if rel.is_empty() {
                self.root.try_clone()?
            } else {
                self.root.open_dir(&rel)?
            };
            let mut names = Vec::new();
            for entry in dir.entries()? {
                let entry = entry?;
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
            names.sort();
            for name in names {
                if is_temp(&name) || (rel.is_empty() && name == HISTORY) {
                    continue;
                }
                let path = if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{rel}/{name}")
                };
                let Ok(meta) = dir.symlink_metadata(&name) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    if depth < SEARCH_MAX_DEPTH {
                        queue.push_back((path, depth + 1));
                    }
                    continue;
                }
                files += 1;
                if files > SEARCH_FILE_LIMIT {
                    stopped = Some(format!("stopped after {SEARCH_FILE_LIMIT} files"));
                    break 'walk;
                }
                let Ok((text, _)) = self.load(&locate(&path)?, SEARCH_FILE_BYTES) else {
                    continue;
                };
                scanned += text.len();
                results.extend(search_text(&path, &text, needle, case_sensitive));
                if results.len() >= SEARCH_RESULT_LIMIT {
                    stopped = Some(format!("showing the first {SEARCH_RESULT_LIMIT} matches"));
                    break 'walk;
                }
                if scanned > SEARCH_SCAN_LIMIT {
                    stopped = Some(format!(
                        "stopped after scanning {} KiB",
                        SEARCH_SCAN_LIMIT / 1024
                    ));
                    break 'walk;
                }
            }
        }
        Ok(finish_search(results, files, stopped, needle))
    }

    fn search_history(&self, loc: &Location, needle: &str, case_sensitive: bool) -> Result<String> {
        let mut names = Vec::new();
        if loc.path.is_empty() {
            for entry in self.history.entries()? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if session::is_record_file(&name) || session::is_tool_file(&name) {
                    names.push(name);
                }
            }
            names.sort();
        } else {
            if !(session::is_record_file(&loc.path) || session::is_tool_file(&loc.path)) {
                bail!("`{}` is not a conversation record", loc.display());
            }
            names.push(loc.path.clone());
        }
        let mut results = Vec::new();
        let mut files = 0;
        let mut stopped = None;
        for name in names {
            files += 1;
            if files > SEARCH_FILE_LIMIT {
                stopped = Some(format!("stopped after {SEARCH_FILE_LIMIT} records"));
                break;
            }
            let target = Location {
                space: Space::History,
                path: name.clone(),
                parts: vec![name.clone()],
            };
            let Ok((text, _)) = self.load(&target, SEARCH_FILE_BYTES) else {
                continue;
            };
            for (index, line) in session::view(&text, SEARCH_LINE_CHARS).iter().enumerate() {
                let haystack = if case_sensitive {
                    line.clone()
                } else {
                    line.to_lowercase()
                };
                if haystack.contains(needle) {
                    results.push(format!(
                        "{HISTORY}/{name}:{}: {}",
                        index + 1,
                        session::truncate_chars(line, SEARCH_LINE_CHARS)
                    ));
                }
            }
            if results.len() >= SEARCH_RESULT_LIMIT {
                stopped = Some(format!("showing the first {SEARCH_RESULT_LIMIT} matches"));
                break;
            }
        }
        Ok(finish_search(results, files, stopped, needle))
    }
}

fn finish_search(
    results: Vec<String>,
    files: usize,
    stopped: Option<String>,
    needle: &str,
) -> String {
    let mut out = String::new();
    if results.is_empty() {
        out.push_str(&format!(
            "no matches for `{}` in {files} files",
            session::truncate_chars(needle, 80)
        ));
    } else {
        let mut chars = 0usize;
        for line in results {
            chars += line.chars().count();
            if chars > SEARCH_OUTPUT_CHARS {
                out.push_str("[search output truncated]\n");
                break;
            }
            out.push_str(&line);
            out.push('\n');
        }
        while out.ends_with('\n') {
            out.pop();
        }
        out.push_str(&format!(
            "\n[{} matches in {files} files]",
            out.matches('\n').count() + 1
        ));
    }
    if let Some(note) = stopped {
        out.push_str(&format!("\n[{note}; narrow the path or query]"));
    }
    out
}

fn search_text(path: &str, text: &str, needle: &str, case_sensitive: bool) -> Vec<String> {
    let mut results = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let haystack;
        let matched = if case_sensitive {
            line.contains(needle)
        } else {
            haystack = line.to_lowercase();
            haystack.contains(needle)
        };
        if matched {
            results.push(format!(
                "{path}:{}: {}",
                index + 1,
                session::truncate_chars(line.trim(), SEARCH_LINE_CHARS)
            ));
            if results.len() >= SEARCH_RESULT_LIMIT {
                break;
            }
        }
    }
    results
}

/// Tool schemas handed to the model. Names and semantics are stable.
pub fn definitions() -> Value {
    json!([
        {"type":"function","function":{
            "name":"list",
            "description":"List entries in a workspace directory. Directories end with `/`. Paths are relative to the workspace root.",
            "parameters":{"type":"object","properties":{
                "path":{"type":"string","description":"Directory path; omit for the workspace root"},
                "recursive":{"type":"boolean","description":"Also walk subdirectories (bounded depth)"}
            },"required":[]}
        }},
        {"type":"function","function":{
            "name":"read",
            "description":"Read a UTF-8 document. Use offset/limit (1-based line numbers) for long documents. sessions/<name>.jsonl reads conversation history as a rendered transcript.",
            "parameters":{"type":"object","properties":{
                "path":{"type":"string"},
                "offset":{"type":"integer","description":"First line, 1-based"},
                "limit":{"type":"integer","description":"Number of lines to return"}
            },"required":["path"]}
        }},
        {"type":"function","function":{
            "name":"write",
            "description":"Create or fully replace a document, atomically. Parent directories are created. Replaces existing content, so read the document first when updating it.",
            "parameters":{"type":"object","properties":{
                "path":{"type":"string"},
                "content":{"type":"string"}
            },"required":["path","content"]}
        }},
        {"type":"function","function":{
            "name":"edit",
            "description":"Replace exactly one occurrence of `old` with `new` in an existing document. Fails if `old` is missing or appears more than once.",
            "parameters":{"type":"object","properties":{
                "path":{"type":"string"},
                "old":{"type":"string","description":"Exact text to replace; must be unique in the document"},
                "new":{"type":"string","description":"Replacement text"}
            },"required":["path","old","new"]}
        }},
        {"type":"function","function":{
            "name":"search",
            "description":"Search literal text across documents. Returns `path:line: text`. Search `sessions` to recall what was actually said.",
            "parameters":{"type":"object","properties":{
                "query":{"type":"string"},
                "path":{"type":"string","description":"Directory or document to search; omit for the whole workspace"},
                "case_sensitive":{"type":"boolean","description":"Default true"}
            },"required":["query"]}
        }},
        {"type":"function","function":{
            "name":"move",
            "description":"Move or rename a document. Refuses to overwrite an existing target.",
            "parameters":{"type":"object","properties":{
                "from":{"type":"string"},
                "to":{"type":"string"}
            },"required":["from","to"]}
        }},
        {"type":"function","function":{
            "name":"delete",
            "description":"Delete one document file. Directories are never deleted recursively.",
            "parameters":{"type":"object","properties":{
                "path":{"type":"string"}
            },"required":["path"]}
        }}
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture {
        dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            crate::workspace::init(dir.path(), &dir.path().join("sessions")).unwrap();
            Self { dir }
        }
        fn store(&self) -> Store {
            Store::open(
                self.dir.path(),
                &self.dir.path().join("sessions"),
                Policy { allow_write: true },
            )
            .unwrap()
        }
        fn read_only(&self) -> Store {
            Store::open(
                self.dir.path(),
                &self.dir.path().join("sessions"),
                Policy { allow_write: false },
            )
            .unwrap()
        }
        fn path(&self, name: &str) -> std::path::PathBuf {
            self.dir.path().join(name)
        }
        fn call(&self, store: &Store, name: &str, args: &str) -> Result<String> {
            store.execute(name, args)
        }
    }

    fn err(result: Result<String>) -> String {
        result.unwrap_err().to_string()
    }

    #[test]
    fn paths_cannot_escape_the_workspace() {
        let f = Fixture::new();
        let store = f.store();
        for path in ["../etc/passwd", "/etc/passwd", "a/../../b", "./../x"] {
            let result = f.call(&store, "read", &format!(r#"{{"path":"{path}"}}"#));
            assert!(result.is_err(), "`{path}` escaped the workspace");
        }
        assert!(
            err(f.call(&store, "write", r#"{"path":"../x.md","content":"x"}"#))
                .contains("must stay inside")
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/passwd", f.path("escape")).unwrap();
            assert!(f.call(&store, "read", r#"{"path":"escape"}"#).is_err());
            std::os::unix::fs::symlink("/tmp", f.path("escape-dir")).unwrap();
            assert!(
                f.call(
                    &store,
                    "write",
                    r#"{"path":"escape-dir/x.md","content":"x"}"#
                )
                .is_err()
            );
        }
    }

    #[test]
    fn writes_are_atomic_and_leave_no_temporary_files() {
        let f = Fixture::new();
        let store = f.store();
        let out = f
            .call(&store, "write", r#"{"path":"memory/a.md","content":"one"}"#)
            .unwrap();
        assert!(out.contains("created memory/a.md"), "{out}");
        assert_eq!(fs::read_to_string(f.path("memory/a.md")).unwrap(), "one");
        f.call(&store, "write", r#"{"path":"memory/a.md","content":"two"}"#)
            .unwrap();
        assert_eq!(fs::read_to_string(f.path("memory/a.md")).unwrap(), "two");
        let leftovers: Vec<_> = fs::read_dir(f.path("memory"))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(TEMP_PREFIX))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn edit_requires_a_unique_match() {
        let f = Fixture::new();
        let store = f.store();
        f.call(
            &store,
            "write",
            r#"{"path":"notes.md","content":"a\nb\na"}"#,
        )
        .unwrap();
        assert!(
            err(f.call(&store, "edit", r#"{"path":"notes.md","old":"a","new":"c"}"#))
                .contains("2 times")
        );
        assert!(
            err(f.call(
                &store,
                "edit",
                r#"{"path":"notes.md","old":"zz","new":"c"}"#
            ))
            .contains("not found")
        );
        f.call(&store, "edit", r#"{"path":"notes.md","old":"b","new":"B"}"#)
            .unwrap();
        assert_eq!(fs::read_to_string(f.path("notes.md")).unwrap(), "a\nB\na");
        assert!(
            err(f.call(&store, "edit", r#"{"path":"gone.md","old":"a","new":"b"}"#))
                .contains("cannot read")
        );
    }

    #[test]
    fn move_and_delete_refuse_dangerous_operations() {
        let f = Fixture::new();
        let store = f.store();
        f.call(&store, "write", r#"{"path":"one.md","content":"x"}"#)
            .unwrap();
        f.call(&store, "write", r#"{"path":"two.md","content":"y"}"#)
            .unwrap();
        assert!(
            err(f.call(&store, "move", r#"{"from":"one.md","to":"two.md"}"#))
                .contains("already exists")
        );
        f.call(&store, "move", r#"{"from":"one.md","to":"dir/three.md"}"#)
            .unwrap();
        assert!(f.path("dir/three.md").is_file());
        assert!(!f.path("one.md").exists());
        assert!(
            err(f.call(&store, "delete", r#"{"path":"dir"}"#))
                .contains("never deleted recursively")
        );
        f.call(&store, "delete", r#"{"path":"dir/three.md"}"#)
            .unwrap();
        assert!(!f.path("dir/three.md").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_directories_cannot_be_used_to_reach_documents() {
        let f = Fixture::new();
        let store = f.store();
        f.call(&store, "write", r#"{"path":"real/note.md","content":"x"}"#)
            .unwrap();
        std::os::unix::fs::symlink("real", f.path("link")).unwrap();
        assert!(err(f.call(&store, "delete", r#"{"path":"link/note.md"}"#)).contains("symlink"));
        assert!(f.path("real/note.md").is_file());
        assert!(
            err(f.call(&store, "move", r#"{"from":"link/note.md","to":"moved.md"}"#))
                .contains("symlink")
        );
        assert!(f.path("real/note.md").is_file());
        assert!(!f.path("moved.md").exists());
        // Reading through an internal symlink is allowed; it cannot escape.
        assert!(f.call(&store, "read", r#"{"path":"link/note.md"}"#).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_history_cannot_bypass_the_read_only_mount() {
        let f = Fixture::new();
        let store = f.store();
        // Sessions live inside the workspace for a self-contained setup.
        let history = f.path("sessions");
        let record = session::Session::open(&history, "chat").unwrap();
        record
            .append(&[json!({"role":"user","content":"secret"})])
            .unwrap();
        std::os::unix::fs::symlink("sessions", f.path("alias")).unwrap();
        assert!(
            err(f.call(&store, "delete", r#"{"path":"alias/chat.jsonl"}"#)).contains("symlink")
        );
        assert!(history.join("chat.jsonl").is_file());
        assert!(
            err(f.call(
                &store,
                "write",
                r#"{"path":"alias/chat.jsonl","content":"x"}"#
            ))
            .contains("symlink")
        );
    }

    #[test]
    fn core_documents_and_history_are_read_only() {
        let f = Fixture::new();
        let store = f.store();
        for doc in ["SOUL.md", "AGENTS.md", "DREAM.md"] {
            let write = format!(r#"{{"path":"{doc}","content":"rewritten"}}"#);
            assert!(err(f.call(&store, "write", &write)).contains("read-only"));
            let edit = format!(r#"{{"path":"{doc}","old":"x","new":"y"}}"#);
            assert!(f.call(&store, "edit", &edit).is_err());
            assert!(
                f.call(&store, "delete", &format!(r#"{{"path":"{doc}"}}"#))
                    .is_err()
            );
            assert!(
                f.call(
                    &store,
                    "move",
                    &format!(r#"{{"from":"{doc}","to":"x.md"}}"#)
                )
                .is_err()
            );
            assert!(
                f.call(
                    &store,
                    "move",
                    &format!(r#"{{"from":"USER.md","to":"{doc}"}}"#)
                )
                .is_err()
            );
        }
        assert!(!fs::read_to_string(f.path("USER.md")).unwrap().is_empty());
        let write = f.call(&store, "write", r#"{"path":"USER.md","content":"mine"}"#);
        assert!(write.is_ok());
        assert_eq!(fs::read_to_string(f.path("USER.md")).unwrap(), "mine");
    }

    #[test]
    fn history_is_readable_but_never_writable() {
        let f = Fixture::new();
        let store = f.store();
        let root = f.path("sessions");
        let s = session::Session::open(&root, "chat").unwrap();
        s.append(&[json!({"role":"user","content":"我喜欢手冲咖啡","_at":1_767_225_600_000u64})])
            .unwrap();
        s.append(&[json!({"role":"user","content":"第二句"})])
            .unwrap();
        let listing = f.call(&store, "list", r#"{"path":"sessions"}"#).unwrap();
        assert!(listing.contains("sessions/chat.jsonl"), "{listing}");
        let read = f
            .call(&store, "read", r#"{"path":"sessions/chat.jsonl"}"#)
            .unwrap();
        assert!(read.contains("我喜欢手冲咖啡"), "{read}");
        assert!(read.contains("2026-01-01"), "{read}");
        let found = f
            .call(&store, "search", r#"{"path":"sessions","query":"手冲"}"#)
            .unwrap();
        assert!(found.contains("sessions/chat.jsonl"), "{found}");
        assert!(
            err(f.call(
                &store,
                "write",
                r#"{"path":"sessions/chat.jsonl","content":"x"}"#
            ))
            .contains("read-only")
        );
        assert!(
            err(f.call(&store, "delete", r#"{"path":"sessions/chat.jsonl"}"#))
                .contains("read-only")
        );
    }

    #[test]
    fn history_read_accepts_records_only() {
        let f = Fixture::new();
        let store = f.store();
        std::fs::write(
            f.path("sessions/ilink-state.json"),
            "{\"bot_token\":\"secret\"}",
        )
        .unwrap();
        let leaked = f.call(&store, "read", r#"{"path":"sessions/ilink-state.json"}"#);
        assert!(
            err(leaked).contains("not a conversation record"),
            "the history mount exposed a non-record file"
        );
        let s = session::Session::open(&f.path("sessions"), "chat").unwrap();
        s.append(&[json!({"role":"user","content":"hello"})])
            .unwrap();
        assert!(
            f.call(&store, "read", r#"{"path":"sessions/chat.jsonl"}"#)
                .is_ok()
        );
        assert!(f.call(&store, "read", r#"{"path":"sessions"}"#).is_err());
    }

    #[test]
    fn a_stale_read_cannot_overwrite_newer_content() {
        let f = Fixture::new();
        let reader = f.store();
        let writer = f.store();
        f.call(
            &reader,
            "write",
            r#"{"path":"MEMORY.md","content":"版本一\n共同的一行"}"#,
        )
        .unwrap();
        let read = f.call(&reader, "read", r#"{"path":"MEMORY.md"}"#).unwrap();
        assert!(read.contains("版本一"));
        // Another writer (another mode or process) updates the same document.
        f.call(
            &writer,
            "write",
            r#"{"path":"MEMORY.md","content":"版本二\n共同的一行"}"#,
        )
        .unwrap();
        let stale = f.call(
            &reader,
            "write",
            r#"{"path":"MEMORY.md","content":"版本一加上我的改动"}"#,
        );
        assert!(
            err(stale).contains("changed since you read it"),
            "silent overwrite"
        );
        let stale_edit = f.call(
            &reader,
            "edit",
            r#"{"path":"MEMORY.md","old":"共同的一行","new":"共同的一行改过"}"#,
        );
        assert!(err(stale_edit).contains("changed since you read it"));
        assert!(
            err(f.call(&reader, "delete", r#"{"path":"MEMORY.md"}"#))
                .contains("changed since you read it")
        );
        assert_eq!(
            std::fs::read_to_string(f.path("MEMORY.md")).unwrap(),
            "版本二\n共同的一行"
        );
        // Re-reading makes the writer current again.
        f.call(&reader, "read", r#"{"path":"MEMORY.md"}"#).unwrap();
        f.call(
            &reader,
            "write",
            r#"{"path":"MEMORY.md","content":"版本二加上我的改动"}"#,
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(f.path("MEMORY.md")).unwrap(),
            "版本二加上我的改动"
        );
    }

    #[test]
    fn creating_and_replacing_documents_does_not_need_a_prior_read() {
        let f = Fixture::new();
        let store = f.store();
        f.call(&store, "write", r#"{"path":"notes/a.md","content":"one"}"#)
            .unwrap();
        f.call(&store, "write", r#"{"path":"notes/a.md","content":"two"}"#)
            .unwrap();
        assert_eq!(fs::read_to_string(f.path("notes/a.md")).unwrap(), "two");
    }

    #[test]
    fn read_output_is_bounded_and_continuable() {
        let f = Fixture::new();
        let store = f.store();
        let body: String = (0..4000)
            .map(|i| format!("第 {i} 行内容内容内容内容\n"))
            .collect();
        f.call(
            &store,
            "write",
            &json!({"path": "big.md", "content": body}).to_string(),
        )
        .unwrap();
        let out = f
            .call(&store, "read", r#"{"path":"big.md","limit":5000}"#)
            .unwrap();
        assert!(
            out.len() <= READ_OUTPUT_BYTES + 300,
            "read returned {} bytes",
            out.len()
        );
        assert!(
            out.contains("output limited to"),
            "{}",
            &out[out.len().saturating_sub(200)..]
        );
        let next = out
            .split("continue with offset=")
            .nth(1)
            .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
            .expect("continuation hint");
        let more = f
            .call(
                &store,
                "read",
                &format!(r#"{{"path":"big.md","offset":{next}}}"#),
            )
            .unwrap();
        assert!(!more.is_empty());
        assert_ne!(more, out);
    }

    #[test]
    fn read_ranges_are_bounded_and_explained() {
        let f = Fixture::new();
        let store = f.store();
        let body: String = (1..=50).map(|i| format!("line {i}\n")).collect();
        f.call(
            &store,
            "write",
            &json!({"path":"long.md","content":body}).to_string(),
        )
        .unwrap();
        let part = f
            .call(
                &store,
                "read",
                r#"{"path":"long.md","offset":10,"limit":3}"#,
            )
            .unwrap();
        assert!(part.starts_with("line 10\nline 11\nline 12"), "{part}");
        assert!(part.contains("continue with offset=13"), "{part}");
        assert!(
            err(f.call(&store, "read", r#"{"path":"long.md","offset":999}"#))
                .contains("past the end")
        );
        assert!(
            f.call(&store, "read", r#"{"path":"long.md","limit":0}"#)
                .is_err()
        );
    }

    #[test]
    fn search_reports_paths_and_limits() {
        let f = Fixture::new();
        let store = f.store();
        f.call(
            &store,
            "write",
            r#"{"path":"memory/food.md","content":"咖啡\n茶"}"#,
        )
        .unwrap();
        let hits = f.call(&store, "search", r#"{"query":"咖啡"}"#).unwrap();
        assert!(hits.contains("memory/food.md:1:"), "{hits}");
        assert!(hits.contains("matches in"), "{hits}");
        let none = f
            .call(&store, "search", r#"{"query":"不存在的词"}"#)
            .unwrap();
        assert!(none.contains("no matches"), "{none}");
        let insensitive = f
            .call(
                &store,
                "search",
                r#"{"query":"TEA","case_sensitive":false}"#,
            )
            .unwrap();
        assert!(insensitive.contains("no matches"), "{insensitive}");
        let missing = f.call(&store, "search", r#"{"path":"nope","query":"x"}"#);
        assert!(missing.is_err());
    }

    #[test]
    fn sizes_and_argument_errors_are_explicit() {
        let f = Fixture::new();
        let store = f.store();
        let big = "x".repeat(DOCUMENT_LIMIT_BYTES + 1);
        let args = json!({"path":"big.md","content":big}).to_string();
        assert!(err(f.call(&store, "write", &args)).contains("at most"));
        assert!(err(f.call(&store, "read", r#"{}"#)).contains("missing required argument"));
        assert!(
            err(f.call(&store, "read", r#"{"path":"MEMORY.md","offset":-1}"#))
                .contains("non-negative")
        );
        assert!(
            err(f.call(&store, "nonsense", r#"{"path":"MEMORY.md"}"#)).contains("unknown tool")
        );
        assert!(err(f.call(&store, "write", r#"{"path":"x.md"}"#)).contains("content"));
    }

    #[test]
    fn writes_can_be_disabled_by_configuration() {
        let f = Fixture::new();
        let store = f.read_only();
        assert!(
            err(f.call(&store, "write", r#"{"path":"x.md","content":"x"}"#)).contains("disabled")
        );
        assert!(f.call(&store, "read", r#"{"path":"MEMORY.md"}"#).is_ok());
    }

    #[test]
    fn listing_marks_directories_and_history() {
        let f = Fixture::new();
        let store = f.store();
        f.call(
            &store,
            "write",
            r#"{"path":"knowledge/a.md","content":"x"}"#,
        )
        .unwrap();
        let root = f.call(&store, "list", r#"{}"#).unwrap();
        assert!(root.contains("sessions/  (read-only"), "{root}");
        assert!(root.contains("knowledge/"), "{root}");
        assert!(root.contains("MEMORY.md"), "{root}");
        let nested = f.call(&store, "list", r#"{"recursive":true}"#).unwrap();
        assert!(nested.contains("knowledge/a.md"), "{nested}");
        let history = f.call(&store, "list", r#"{"path":"sessions"}"#);
        assert!(history.is_err());
    }

    #[test]
    fn tool_definitions_cover_the_primitives() {
        let names: Vec<String> = definitions()
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            vec!["list", "read", "write", "edit", "search", "move", "delete"]
        );
    }
}
