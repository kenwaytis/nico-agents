use crate::i18n::t;
use anyhow::{Context, Result, bail};
use fs2::FileExt;
use serde_json::Value;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// Largest single conversation record the store accepts, in bytes.
const MAX_RECORD_BYTES: u64 = 512 * 1024;
const LOAD_BYTES: u64 = 1024 * 1024;
const LOAD_TURNS: usize = 20;

pub fn validate_name(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        bail!("{}", t("session.err.invalid_name"));
    }
    Ok(())
}

/// True for `<name>.jsonl` conversation records.
pub fn is_record_file(name: &str) -> bool {
    name.strip_suffix(".jsonl")
        .is_some_and(|stem| !stem.is_empty() && !stem.ends_with(".tools"))
}

/// True for `<name>.tools.jsonl` tool execution records.
pub fn is_tool_file(name: &str) -> bool {
    name.strip_suffix(".tools.jsonl")
        .is_some_and(|stem| !stem.is_empty())
}

/// Creates the session directory with private permissions.
pub fn ensure_root(root: &Path) -> Result<()> {
    fs::create_dir_all(root)?;
    #[cfg(unix)]
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

pub struct Session(PathBuf, std::fs::File);

impl Drop for Session {
    fn drop(&mut self) {
        // Explicitly release `flock` on the open file description before closing
        // the fd so a concurrent `bash` fork() (between fork and exec/O_CLOEXEC)
        // cannot keep the session lock alive past `Session::drop`.
        let _ = self.1.unlock();
    }
}

impl Session {
    /// Opens one session inside `root`, acquiring its single-writer lock.
    pub fn open(root: &Path, id: &str) -> Result<Self> {
        validate_name(id)?;
        ensure_root(root)?;
        let mut lock_options = OpenOptions::new();
        lock_options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        lock_options.mode(0o600);
        let lock = lock_options.open(root.join(format!("{id}.lock")))?;
        lock.try_lock_exclusive()
            .with_context(|| t("session.err.in_use"))?;
        Ok(Self(root.join(format!("{id}.jsonl")), lock))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    /// Number of bytes already persisted; the position Dreaming resumes from.
    pub fn record_bytes(&self) -> Result<u64> {
        let _held_lock = &self.1;
        match fs::metadata(&self.0) {
            Ok(meta) => Ok(meta.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e.into()),
        }
    }
    pub fn load(&self) -> Result<Vec<Value>> {
        let _held_lock = &self.1;
        let mut file = match fs::File::open(&self.0) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let len = file.metadata()?.len();
        let offset = len.saturating_sub(LOAD_BYTES);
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
        if turns.len() > LOAD_TURNS {
            turns.drain(..turns.len() - LOAD_TURNS);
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
        if data.len() as u64 > MAX_RECORD_BYTES {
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

/// One persisted conversation record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub bytes: u64,
    pub modified_ms: u64,
}

pub fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push('…');
    out
}

pub fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Renders one conversation record as display lines.
///
/// Provider-internal fields (`_`-prefixed) are omitted so history stays
/// readable and cheap enough to include in a prompt.
pub fn render_turn(turn: &[Value], max_text: usize) -> Vec<String> {
    let mut calls: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    let mut skills_used: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for message in turn {
        if let Some(skill) = message.get("_skill").and_then(Value::as_str)
            && !skill.is_empty()
        {
            skills_used.insert(skill.to_owned());
        }
        if let Some(items) = message["tool_calls"].as_array() {
            for call in items {
                let id = call["id"].as_str().unwrap_or("").to_owned();
                let name = call["function"]["name"].as_str().unwrap_or("tool");
                let arguments = call["function"]["arguments"].as_str().unwrap_or("");
                if name == "read"
                    && let Ok(parsed_args) = serde_json::from_str::<Value>(arguments)
                    && let Some(path) = parsed_args.get("path").and_then(Value::as_str)
                    && let Some(skill_name) = crate::skills::skill_name_from_read_path(path)
                {
                    skills_used.insert(skill_name);
                }
                calls.insert(
                    id,
                    format!("{name}({})", truncate_chars(&collapse(arguments), 180)),
                );
            }
        }
    }
    let mut lines = Vec::new();
    if !skills_used.is_empty() {
        let joined: Vec<&str> = skills_used.iter().map(String::as_str).collect();
        lines.push(format!("skills used: {}", joined.join(", ")));
    }
    for message in turn {
        let at = message["_at"]
            .as_u64()
            .map(|ms| format!("[{}] ", crate::runtime::format_utc(ms)))
            .unwrap_or_default();
        match message["role"].as_str().unwrap_or("") {
            "user" => {
                if let Some(content) = message["content"].as_str()
                    && !content.trim().is_empty()
                {
                    lines.push(format!(
                        "{at}user: {}",
                        truncate_chars(&collapse(content), max_text)
                    ));
                }
            }
            "assistant" => {
                if let Some(content) = message["content"].as_str()
                    && !content.trim().is_empty()
                {
                    lines.push(format!(
                        "{at}assistant: {}",
                        truncate_chars(&collapse(content), max_text)
                    ));
                }
            }
            "tool" => {
                let id = message["tool_call_id"].as_str().unwrap_or("");
                let call = calls.get(id).cloned().unwrap_or_else(|| "tool".to_owned());
                let result = message["content"].as_str().unwrap_or("");
                let mut rendered = truncate_chars(&collapse(result), max_text.min(300));
                if let Some(images) = message.get("_images").and_then(Value::as_array)
                    && !images.is_empty()
                    && !rendered.contains("image/")
                {
                    let mimes: Vec<&str> = images
                        .iter()
                        .filter_map(|i| i["mime_type"].as_str())
                        .collect();
                    if !mimes.is_empty() {
                        if !rendered.is_empty() {
                            rendered.push(' ');
                        }
                        rendered.push_str(&format!("[images: {}]", mimes.join(", ")));
                    }
                }
                lines.push(format!("{at}tool {call} -> {rendered}"));
            }
            _ => {}
        }
    }
    lines
}

/// Renders one tool-execution event from `<session>.tools.jsonl`.
fn render_event(event: &Value) -> String {
    let state = event["state"].as_str().unwrap_or("?");
    let name = event["name"].as_str().unwrap_or("tool");
    let detail = event
        .get("arguments")
        .filter(|value| !value.is_null())
        .map(|value| truncate_chars(&collapse(&value.to_string()), 120))
        .or_else(|| {
            event["result"]
                .as_str()
                .map(|result| truncate_chars(&collapse(result), 200))
        })
        .unwrap_or_default();
    if detail.is_empty() {
        format!("tool {state}: {name}")
    } else {
        format!("tool {state}: {name} {detail}")
    }
}

/// Renders a whole record file (conversation or tool log) for reading or searching.
pub fn view(text: &str, max_text: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut turn = 0usize;
    for raw in text.lines() {
        match serde_json::from_str::<Vec<Value>>(raw) {
            Ok(messages) => {
                turn += 1;
                lines.extend(render_turn(&messages, max_text));
                lines.push(format!("--- turn {turn}"));
            }
            Err(_) => match serde_json::from_str::<Value>(raw) {
                Ok(event) if event["state"].is_string() => lines.push(render_event(&event)),
                _ => lines.push(format!("[unparsed record] {}", truncate_chars(raw, 200))),
            },
        }
    }
    lines
}

fn modified_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Lists conversation records (tool logs excluded), sorted by name.
pub fn list(root: &Path) -> Result<Vec<Entry>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut records = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_record_file(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        records.push(Entry {
            name,
            bytes: meta.len(),
            modified_ms: modified_ms(&meta),
        });
    }
    records.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(records)
}

/// Records read from `offset` onwards, without loading the whole file.
#[derive(Debug, Default)]
pub struct Tail {
    pub turns: Vec<Vec<Value>>,
    /// Offset to resume from once these turns have been fully handled.
    pub next: u64,
    /// Why reading stopped early, if it did.
    pub stopped: Option<String>,
}

/// Reads complete records starting at `offset`, within a byte budget.
///
/// A single record that starts inside the budget is read completely, so the
/// caller never sees a half record. When `stopped` is set the caller must not
/// advance past `next`: a malformed or truncated record is preserved for
/// inspection instead of being skipped.
pub fn read_turns(root: &Path, name: &str, offset: u64, budget: usize) -> Result<Tail> {
    if !is_record_file(name) {
        bail!("not a session record");
    }
    let path = root.join(name);
    let mut file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Tail {
                stopped: Some("session record disappeared".into()),
                ..Tail::default()
            });
        }
        Err(e) => return Err(e.into()),
    };
    let len = file.metadata()?.len();
    let (start, shrink) = if offset <= len {
        (offset, false)
    } else {
        (0, true)
    };
    let mut tail = if shrink {
        Tail {
            stopped: Some("session record shrank; resuming from the start".into()),
            ..Tail::default()
        }
    } else {
        Tail::default()
    };
    file.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::new(file.take(len - start));
    let mut consumed = start;
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line).context("session read failed")?;
        if read == 0 {
            break;
        }
        if !line.ends_with('\n') {
            tail.stopped = Some(format!(
                "record at byte {consumed} is truncated; left for manual repair"
            ));
            break;
        }
        if !tail.turns.is_empty() && consumed - start + read as u64 > budget as u64 {
            break;
        }
        if read as u64 > MAX_RECORD_BYTES {
            tail.stopped = Some(format!(
                "record at byte {consumed} exceeds the record limit"
            ));
            break;
        }
        match serde_json::from_str::<Vec<Value>>(&line) {
            Ok(turn) => tail.turns.push(turn),
            Err(_) => {
                tail.stopped = Some(format!(
                    "record at byte {consumed} is malformed; left for manual repair"
                ));
                break;
            }
        }
        consumed += read as u64;
        if consumed - start >= budget as u64 {
            break;
        }
    }
    tail.next = consumed;
    Ok(tail)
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
            .open(s.path())
            .unwrap()
            .write_all(b"[")
            .unwrap();
        assert!(s.load().is_err());
        assert!(Session::open(d.path(), "../secret").is_err());
    }
    #[test]
    fn record_names_are_classified() {
        assert!(is_record_file("demo.jsonl"));
        assert!(!is_record_file("demo.tools.jsonl"));
        assert!(is_tool_file("demo.tools.jsonl"));
        assert!(!is_tool_file("demo.jsonl"));
        assert!(!is_record_file(".jsonl"));
        assert!(!is_record_file("notes.md"));
    }
    #[test]
    fn incremental_reads_advance_by_whole_records() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::open(d.path(), "grow").unwrap();
        s.append(&[serde_json::json!({"role":"user","content":"one"})])
            .unwrap();
        let first = read_turns(d.path(), "grow.jsonl", 0, 1024).unwrap();
        assert_eq!(first.turns.len(), 1);
        assert_eq!(first.next, s.record_bytes().unwrap());
        let again = read_turns(d.path(), "grow.jsonl", first.next, 1024).unwrap();
        assert!(again.turns.is_empty());
        assert_eq!(again.next, first.next);
        s.append(&[serde_json::json!({"role":"user","content":"two"})])
            .unwrap();
        let third = read_turns(d.path(), "grow.jsonl", first.next, 1024).unwrap();
        assert_eq!(third.turns.len(), 1);
        assert_eq!(third.turns[0][0]["content"], "two");
    }
    #[test]
    fn malformed_record_is_not_consumed() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::open(d.path(), "bad").unwrap();
        s.append(&[serde_json::json!({"role":"user","content":"ok"})])
            .unwrap();
        let good = s.record_bytes().unwrap();
        OpenOptions::new()
            .append(true)
            .open(s.path())
            .unwrap()
            .write_all(b"{}\n")
            .unwrap();
        let tail = read_turns(d.path(), "bad.jsonl", good, 4096).unwrap();
        assert!(tail.stopped.as_deref().unwrap().contains("malformed"));
        assert_eq!(tail.next, good);
    }
    #[test]
    fn tool_event_logs_render_as_a_trace() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::open(d.path(), "trace").unwrap();
        s.tool_event(
            &serde_json::json!({"state":"started","name":"read","arguments":{"path":"MEMORY.md"}}),
        )
        .unwrap();
        s.tool_event(&serde_json::json!({"state":"finished","name":"read","result":"第一条记忆"}))
            .unwrap();
        let text = std::fs::read_to_string(d.path().join("trace.tools.jsonl")).unwrap();
        let lines = view(&text, 240);
        assert!(lines[0].contains("tool started: read"), "{:?}", lines);
        assert!(lines[0].contains("MEMORY.md"));
        assert!(lines[1].contains("tool finished: read"));
        assert!(lines[1].contains("第一条记忆"));
    }

    #[test]
    fn listing_excludes_tool_logs_and_locks() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::open(d.path(), "a").unwrap();
        s.append(&[serde_json::json!({"role":"user","content":"x"})])
            .unwrap();
        s.tool_event(&serde_json::json!({"state":"started"}))
            .unwrap();
        let names: Vec<String> = list(d.path())
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, vec!["a.jsonl".to_owned()]);
    }
}
