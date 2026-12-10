//! Append-only conversation store with Compaction Records and a rebuildable index.
//!
//! Compacting context never deletes history: raw messages stay append-only in
//! `<session>.jsonl`, while each compaction appends a structured `CompactionRecord`.
//! Active context is reconstructed from the latest valid Compaction Record plus
//! messages from `kept_from_offset` onwards, using a disposable, rebuildable
//! `<session>.index.json` sidecar so long-running sessions stay O(active_window)
//! in both I/O and memory.
//!
//! Legacy v0.1–v0.5 lines (one JSON array of messages per line) remain 100%
//! readable and coexist seamlessly with v0.6.0 structured object records.

use crate::i18n::t;
use anyhow::{Context, Result, bail};
use fs2::FileExt;
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// Single-line corruption/OOM sanity guard when reading untrusted files (16 MiB).
/// Individual messages are already per-operation bounded, so normal operation never
/// approaches this cap.
const MAX_LINE_BYTES: u64 = 16 * 1024 * 1024;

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

/// True for `<name>.jsonl` conversation records (including relative `archive/<day>/<name>.jsonl`).
pub fn is_record_file(name: &str) -> bool {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    base.strip_suffix(".jsonl")
        .is_some_and(|stem| !stem.is_empty() && !stem.ends_with(".tools"))
}

/// True for `<name>.tools.jsonl` tool execution records.
pub fn is_tool_file(name: &str) -> bool {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    base.strip_suffix(".tools.jsonl")
        .is_some_and(|stem| !stem.is_empty())
}

/// Creates the session directory with private permissions.
pub fn ensure_root(root: &Path) -> Result<()> {
    fs::create_dir_all(root)?;
    #[cfg(unix)]
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Persistent Compaction Record appended to `<session>.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompactionRecord {
    pub seq: u64,
    pub ts_ms: u64,
    /// Byte offset of this compaction record itself inside `<session>.jsonl`.
    pub record_offset: u64,
    /// Inclusive sequence range of compacted source records.
    pub compacted_from_seq: u64,
    pub compacted_to_seq: u64,
    /// Byte offset range of compacted source records inside `<session>.jsonl`.
    pub compacted_from_offset: u64,
    pub compacted_to_offset: u64,
    /// Sequence and byte offset where kept post-compaction messages begin.
    pub kept_from_seq: u64,
    pub kept_from_offset: u64,
    /// Structured summary preserving task goal, decisions, state, and raw references.
    pub summary: String,
    pub tokens_before: usize,
    pub tokens_after: usize,
    pub provider: String,
    pub model: String,
    pub reason: String,
    pub activated_skills: Vec<String>,
}

impl CompactionRecord {
    pub fn to_json(&self) -> Value {
        json!({
            "type": "compaction",
            "seq": self.seq,
            "ts_ms": self.ts_ms,
            "compacted_from_seq": self.compacted_from_seq,
            "compacted_to_seq": self.compacted_to_seq,
            "compacted_from_offset": self.compacted_from_offset,
            "compacted_to_offset": self.compacted_to_offset,
            "kept_from_seq": self.kept_from_seq,
            "kept_from_offset": self.kept_from_offset,
            "summary": self.summary,
            "tokens_before": self.tokens_before,
            "tokens_after": self.tokens_after,
            "provider": self.provider,
            "model": self.model,
            "reason": self.reason,
            "activated_skills": self.activated_skills,
        })
    }

    pub fn from_json(value: &Value, record_offset: u64) -> Option<Self> {
        if value.get("type").and_then(Value::as_str) != Some("compaction") {
            return None;
        }
        let summary = value.get("summary")?.as_str()?.to_owned();
        let activated_skills = value
            .get("activated_skills")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            seq: value["seq"].as_u64().unwrap_or(0),
            ts_ms: value["ts_ms"].as_u64().unwrap_or(0),
            record_offset,
            compacted_from_seq: value["compacted_from_seq"].as_u64().unwrap_or(0),
            compacted_to_seq: value["compacted_to_seq"].as_u64().unwrap_or(0),
            compacted_from_offset: value["compacted_from_offset"].as_u64().unwrap_or(0),
            compacted_to_offset: value["compacted_to_offset"].as_u64().unwrap_or(0),
            kept_from_seq: value["kept_from_seq"].as_u64().unwrap_or(0),
            kept_from_offset: value["kept_from_offset"].as_u64().unwrap_or(record_offset),
            summary,
            tokens_before: value["tokens_before"].as_u64().unwrap_or(0) as usize,
            tokens_after: value["tokens_after"].as_u64().unwrap_or(0) as usize,
            provider: value["provider"].as_str().unwrap_or("").to_owned(),
            model: value["model"].as_str().unwrap_or("").to_owned(),
            reason: value["reason"].as_str().unwrap_or("").to_owned(),
            activated_skills,
        })
    }

    /// Renders this Compaction Record as the leading user-role context handoff
    /// message for model requests.
    pub fn as_context_message(&self, session_path: &Path) -> Value {
        let mut content = format!(
            "[Context Compaction Summary — raw session history preserved at {} (bytes {}..{}, seq {}..{})]\n\n{}",
            session_path.display(),
            self.compacted_from_offset,
            self.compacted_to_offset,
            self.compacted_from_seq,
            self.compacted_to_seq,
            self.summary.trim()
        );
        if !self.activated_skills.is_empty() {
            content.push_str(&format!(
                "\n\n[Previously activated skills before compaction: {}. Re-read their SKILL.md via `read` if still relevant.]",
                self.activated_skills.join(", ")
            ));
        }
        json!({
            "role": "user",
            "content": content,
            "_compaction": true,
            "_compaction_seq": self.seq,
            "_at": self.ts_ms,
        })
    }
}

/// One message loaded from `<session>.jsonl` together with its append-only coordinates.
#[derive(Clone, Debug)]
pub struct IndexedMessage {
    pub seq: u64,
    pub start_offset: u64,
    pub end_offset: u64,
    pub message: Value,
}

/// Coordinates returned after appending a single record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppendedRecord {
    pub seq: u64,
    pub start_offset: u64,
    pub end_offset: u64,
}

/// Active context reconstructed from the latest Compaction Record plus
/// kept/subsequent messages.
#[derive(Clone, Debug, Default)]
pub struct ActiveContext {
    pub compaction: Option<CompactionRecord>,
    pub messages: Vec<IndexedMessage>,
    pub compaction_count: u64,
    pub file_bytes: u64,
    pub next_seq: u64,
}

impl ActiveContext {
    /// Flattens into the model-ready message sequence (`[compaction_summary?, ...messages]`).
    pub fn into_model_messages(self, session_path: &Path) -> Vec<Value> {
        let mut out =
            Vec::with_capacity(self.messages.len() + usize::from(self.compaction.is_some()));
        if let Some(comp) = &self.compaction {
            out.push(comp.as_context_message(session_path));
        }
        out.extend(self.messages.into_iter().map(|m| m.message));
        out
    }
}

/// Disposable, rebuildable index sidecar (`<session>.index.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionIndex {
    pub file_bytes: u64,
    pub next_seq: u64,
    pub message_count: u64,
    pub compaction_count: u64,
    pub last_compaction_offset: Option<u64>,
    pub last_kept_offset: u64,
    pub last_input_tokens: u64,
    pub last_output_tokens: u64,
    pub active_tokens_est: usize,
    pub updated_ms: u64,
}

impl SessionIndex {
    fn to_json(&self) -> Value {
        json!({
            "version": 1,
            "file_bytes": self.file_bytes,
            "next_seq": self.next_seq,
            "message_count": self.message_count,
            "compaction_count": self.compaction_count,
            "last_compaction_offset": self.last_compaction_offset,
            "last_kept_offset": self.last_kept_offset,
            "last_input_tokens": self.last_input_tokens,
            "last_output_tokens": self.last_output_tokens,
            "active_tokens_est": self.active_tokens_est,
            "updated_ms": self.updated_ms,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        if v.get("version").and_then(Value::as_u64) != Some(1) {
            return None;
        }
        Some(Self {
            file_bytes: v["file_bytes"].as_u64()?,
            next_seq: v["next_seq"].as_u64().unwrap_or(1).max(1),
            message_count: v["message_count"].as_u64().unwrap_or(0),
            compaction_count: v["compaction_count"].as_u64().unwrap_or(0),
            last_compaction_offset: v["last_compaction_offset"].as_u64(),
            last_kept_offset: v["last_kept_offset"].as_u64().unwrap_or(0),
            last_input_tokens: v["last_input_tokens"].as_u64().unwrap_or(0),
            last_output_tokens: v["last_output_tokens"].as_u64().unwrap_or(0),
            active_tokens_est: v["active_tokens_est"].as_u64().unwrap_or(0) as usize,
            updated_ms: v["updated_ms"].as_u64().unwrap_or(0),
        })
    }
}

pub fn index_path_for(record_path: &Path) -> PathBuf {
    record_path.with_extension("index.json")
}

/// Reads `<session>.index.json` without acquiring a write lock (used by `nico status`).
pub fn read_index_readonly(root: &Path, id: &str) -> Option<SessionIndex> {
    if validate_name(id).is_err() {
        return None;
    }
    let record_path = root.join(format!("{id}.jsonl"));
    let idx_path = index_path_for(&record_path);
    if let Ok(bytes) = fs::read(&idx_path)
        && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
        && let Some(idx) = SessionIndex::from_json(&val)
    {
        return Some(idx);
    }
    // Fall back to a lightweight streaming scan if the index sidecar doesn't exist yet.
    if record_path.is_file() {
        scan_index(&record_path).ok()
    } else {
        None
    }
}

/// One parsed line from `<session>.jsonl`.
enum ParsedLine {
    LegacyTurn(Vec<Value>),
    Message { seq: u64, message: Value },
    Compaction(CompactionRecord),
    Meta,
}

fn parse_jsonl_line(line: &str, line_offset: u64) -> Result<ParsedLine> {
    let value: Value = serde_json::from_str(line).context("malformed session record")?;
    match value {
        Value::Array(turn) => Ok(ParsedLine::LegacyTurn(turn)),
        Value::Object(ref map) => match map.get("type").and_then(Value::as_str) {
            Some("message") => {
                let seq = map.get("seq").and_then(Value::as_u64).unwrap_or(0);
                let message = map
                    .get("message")
                    .cloned()
                    .context("session message record missing `message` field")?;
                Ok(ParsedLine::Message { seq, message })
            }
            Some("compaction") => {
                let record = CompactionRecord::from_json(&value, line_offset)
                    .context("malformed compaction record")?;
                Ok(ParsedLine::Compaction(record))
            }
            Some("session_meta") | Some("task_event") => Ok(ParsedLine::Meta),
            _ => bail!("malformed session record"),
        },
        _ => bail!("malformed session record"),
    }
}

/// Streaming O(1)-memory scan of `<session>.jsonl` to rebuild `SessionIndex`.
fn scan_index(path: &Path) -> Result<SessionIndex> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SessionIndex {
                next_seq: 1,
                ..SessionIndex::default()
            });
        }
        Err(e) => return Err(e.into()),
    };
    let len = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let mut offset = 0u64;
    let mut seq = 0u64;
    let mut message_count = 0u64;
    let mut compaction_count = 0u64;
    let mut last_compaction_offset: Option<u64> = None;
    let mut last_kept_offset = 0u64;
    let mut active_tokens_est = 0usize;
    let mut last_input_tokens = 0u64;
    let mut last_output_tokens = 0u64;
    let mut line = String::new();

    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            break;
        }
        if !line.ends_with('\n') {
            bail!("incomplete session tail; inspect and repair file before continuing");
        }
        if read as u64 > MAX_LINE_BYTES {
            bail!("session record exceeds single-line safety limit");
        }
        let line_start = offset;
        offset += read as u64;
        match parse_jsonl_line(&line, line_start)? {
            ParsedLine::LegacyTurn(turn) => {
                for msg in &turn {
                    seq += 1;
                    message_count += 1;
                    active_tokens_est = active_tokens_est
                        .saturating_add(crate::context::estimate_message_tokens(msg));
                    if let Some(u) = msg
                        .get("_usage")
                        .and_then(crate::context::TokenUsage::from_json)
                    {
                        last_input_tokens = u.input_tokens;
                        last_output_tokens = u.output_tokens;
                    }
                }
            }
            ParsedLine::Message {
                seq: rec_seq,
                message,
            } => {
                seq = seq.max(rec_seq).max(seq + 1);
                message_count += 1;
                active_tokens_est = active_tokens_est
                    .saturating_add(crate::context::estimate_message_tokens(&message));
                if let Some(u) = message
                    .get("_usage")
                    .and_then(crate::context::TokenUsage::from_json)
                {
                    last_input_tokens = u.input_tokens;
                    last_output_tokens = u.output_tokens;
                }
            }
            ParsedLine::Compaction(rec) => {
                seq = seq.max(rec.seq).max(seq + 1);
                compaction_count += 1;
                last_compaction_offset = Some(line_start);
                last_kept_offset = rec.kept_from_offset.min(line_start);
                active_tokens_est = rec.tokens_after;
            }
            ParsedLine::Meta => {}
        }
    }

    Ok(SessionIndex {
        file_bytes: len,
        next_seq: seq + 1,
        message_count,
        compaction_count,
        last_compaction_offset,
        last_kept_offset,
        last_input_tokens,
        last_output_tokens,
        active_tokens_est,
        updated_ms: crate::runtime::now_ms(),
    })
}

pub struct Session {
    path: PathBuf,
    lock: std::fs::File,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Explicitly release `flock` on the open file description before closing
        // the fd so a concurrent `bash` fork() (between fork and exec/O_CLOEXEC)
        // cannot keep the session lock alive past `Session::drop`.
        let _ = self.lock.unlock();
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
        Ok(Self {
            path: root.join(format!("{id}.jsonl")),
            lock,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Number of bytes already persisted; the position Dreaming resumes from.
    pub fn record_bytes(&self) -> Result<u64> {
        let _held_lock = &self.lock;
        match fs::metadata(&self.path) {
            Ok(meta) => Ok(meta.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e.into()),
        }
    }

    fn load_or_rebuild_index(&self) -> Result<SessionIndex> {
        let actual_len = self.record_bytes()?;
        let idx_path = index_path_for(&self.path);
        if let Ok(bytes) = fs::read(&idx_path)
            && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
            && let Some(idx) = SessionIndex::from_json(&val)
            && idx.file_bytes == actual_len
        {
            // Verify that a cached compaction offset still points at a valid compaction line.
            if let Some(comp_off) = idx.last_compaction_offset {
                if self.verify_compaction_at(comp_off) {
                    return Ok(idx);
                }
            } else {
                return Ok(idx);
            }
        }
        let rebuilt = scan_index(&self.path)?;
        let _ = self.save_index(&rebuilt);
        Ok(rebuilt)
    }

    fn verify_compaction_at(&self, offset: u64) -> bool {
        let Ok(mut file) = fs::File::open(&self.path) else {
            return false;
        };
        if file.seek(SeekFrom::Start(offset)).is_err() {
            return false;
        }
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || !line.ends_with('\n') {
            return false;
        }
        matches!(
            parse_jsonl_line(&line, offset),
            Ok(ParsedLine::Compaction(_))
        )
    }

    pub fn save_index(&self, index: &SessionIndex) -> Result<()> {
        let idx_path = index_path_for(&self.path);
        let bytes = serde_json::to_vec_pretty(&index.to_json())?;
        crate::paths::write_atomic(&idx_path, &bytes, true)
    }

    pub fn index(&self) -> Result<SessionIndex> {
        self.load_or_rebuild_index()
    }

    /// Updates the index's observed token telemetry (non-critical derived metadata).
    pub fn update_usage_telemetry(
        &self,
        input_tokens: u64,
        output_tokens: u64,
        active_tokens_est: usize,
    ) {
        if let Ok(mut idx) = self.load_or_rebuild_index() {
            if input_tokens > 0 {
                idx.last_input_tokens = input_tokens;
            }
            if output_tokens > 0 {
                idx.last_output_tokens = output_tokens;
            }
            idx.active_tokens_est = active_tokens_est;
            idx.updated_ms = crate::runtime::now_ms();
            let _ = self.save_index(&idx);
        }
    }

    /// Loads active context starting from the latest valid Compaction Record
    /// without scanning older compacted history.
    pub fn load_active_context(&self) -> Result<ActiveContext> {
        let _held_lock = &self.lock;
        let len = self.record_bytes()?;
        if len == 0 {
            return Ok(ActiveContext {
                next_seq: 1,
                ..ActiveContext::default()
            });
        }
        let index = self.load_or_rebuild_index()?;
        let start_offset = if index.last_compaction_offset.is_some() {
            index.last_kept_offset.min(len)
        } else {
            0
        };
        let mut file = fs::File::open(&self.path)?;
        file.seek(SeekFrom::Start(start_offset))?;
        let mut reader = BufReader::new(file);
        let mut offset = start_offset;
        let mut seq = 0u64;
        let mut latest_compaction: Option<CompactionRecord> = None;
        let mut all_since_start: Vec<IndexedMessage> = Vec::new();
        let mut line = String::new();

        loop {
            line.clear();
            let read = reader.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            if !line.ends_with('\n') {
                bail!("incomplete session tail; inspect and repair file before continuing");
            }
            if read as u64 > MAX_LINE_BYTES {
                bail!("session record exceeds single-line safety limit");
            }
            let line_start = offset;
            offset += read as u64;
            match parse_jsonl_line(&line, line_start)? {
                ParsedLine::LegacyTurn(turn) => {
                    for msg in turn {
                        seq += 1;
                        all_since_start.push(IndexedMessage {
                            seq,
                            start_offset: line_start,
                            end_offset: offset,
                            message: msg,
                        });
                    }
                }
                ParsedLine::Message {
                    seq: rec_seq,
                    message,
                } => {
                    let effective_seq = if rec_seq > 0 { rec_seq } else { seq + 1 };
                    seq = seq.max(effective_seq);
                    all_since_start.push(IndexedMessage {
                        seq: effective_seq,
                        start_offset: line_start,
                        end_offset: offset,
                        message,
                    });
                }
                ParsedLine::Compaction(rec) => {
                    seq = seq.max(rec.seq);
                    latest_compaction = Some(rec);
                }
                ParsedLine::Meta => {}
            }
        }

        // Keep only messages at or after the latest compaction's `kept_from_offset`
        // (and any messages appended after the compaction record itself).
        let messages = match &latest_compaction {
            Some(comp) => all_since_start
                .into_iter()
                .filter(|m| {
                    m.start_offset >= comp.kept_from_offset
                        && (comp.kept_from_seq == 0
                            || m.seq >= comp.kept_from_seq
                            || m.start_offset > comp.record_offset)
                })
                .collect(),
            None => all_since_start,
        };

        Ok(ActiveContext {
            compaction: latest_compaction,
            messages,
            compaction_count: index.compaction_count,
            file_bytes: len,
            next_seq: index.next_seq.max(seq + 1),
        })
    }

    /// Loads model-ready active messages (no artificial turn or byte truncation).
    pub fn load(&self) -> Result<Vec<Value>> {
        let active = self.load_active_context()?;
        Ok(active.into_model_messages(&self.path))
    }

    /// Appends one tool-execution trace event to `<session>.tools.jsonl`.
    pub fn tool_event(&self, event: &Value) -> Result<()> {
        let path = self.path.with_extension("tools.jsonl");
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

    /// Looks up finished tool events by `call_id` from `<session>.tools.jsonl`
    /// for crash recovery (when a tool completed before its session message persisted).
    pub fn find_tool_finish_events(&self, call_ids: &[&str]) -> Result<HashMap<String, Value>> {
        let mut found = HashMap::new();
        if call_ids.is_empty() {
            return Ok(found);
        }
        let wanted: BTreeSet<&str> = call_ids.iter().copied().collect();
        let path = self.path.with_extension("tools.jsonl");
        let file = match fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(found),
            Err(e) => return Err(e.into()),
        };
        let reader = BufReader::new(file);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            let Ok(event) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if event["state"].as_str() == Some("finished")
                && let Some(id) = event["call_id"].as_str()
                && wanted.contains(id)
            {
                found.insert(id.to_owned(), event);
            }
        }
        Ok(found)
    }

    fn append_raw_line(&self, data: &[u8]) -> Result<(u64, u64)> {
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&self.path)?;
        #[cfg(unix)]
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        let start = file.metadata()?.len();
        file.write_all(data)?;
        file.sync_data()?;
        Ok((start, start + data.len() as u64))
    }

    /// Incrementally appends a single structured message record to `<session>.jsonl`.
    pub fn append_message(&self, message: &Value, task_id: Option<&str>) -> Result<AppendedRecord> {
        let mut idx = self.load_or_rebuild_index()?;
        let seq = idx.next_seq.max(1);
        let ts_ms = message["_at"]
            .as_u64()
            .unwrap_or_else(crate::runtime::now_ms);
        let mut envelope = json!({
            "type": "message",
            "seq": seq,
            "ts_ms": ts_ms,
            "message": message,
        });
        if let Some(tid) = task_id {
            envelope["task_id"] = json!(tid);
        }
        let mut data = serde_json::to_vec(&envelope)?;
        data.push(b'\n');
        let (start_offset, end_offset) = self.append_raw_line(&data)?;
        idx.file_bytes = end_offset;
        idx.next_seq = seq + 1;
        idx.message_count += 1;
        idx.active_tokens_est = idx
            .active_tokens_est
            .saturating_add(crate::context::estimate_message_tokens(message));
        if let Some(u) = message
            .get("_usage")
            .and_then(crate::context::TokenUsage::from_json)
        {
            idx.last_input_tokens = u.input_tokens;
            idx.last_output_tokens = u.output_tokens;
        }
        idx.updated_ms = ts_ms;
        let _ = self.save_index(&idx);
        Ok(AppendedRecord {
            seq,
            start_offset,
            end_offset,
        })
    }

    /// Appends a Compaction Record without modifying or deleting any prior history.
    pub fn append_compaction(&self, record: &mut CompactionRecord) -> Result<u64> {
        let mut idx = self.load_or_rebuild_index()?;
        let seq = idx.next_seq.max(1);
        record.seq = seq;
        let mut data = serde_json::to_vec(&record.to_json())?;
        data.push(b'\n');
        let (start_offset, end_offset) = self.append_raw_line(&data)?;
        record.record_offset = start_offset;
        idx.file_bytes = end_offset;
        idx.next_seq = seq + 1;
        idx.compaction_count += 1;
        idx.last_compaction_offset = Some(start_offset);
        idx.last_kept_offset = record.kept_from_offset.min(start_offset);
        idx.active_tokens_est = record.tokens_after;
        idx.updated_ms = record.ts_ms;
        let _ = self.save_index(&idx);
        Ok(start_offset)
    }

    /// Appends a lightweight session metadata line (e.g. daily rotation header).
    pub fn append_meta(&self, meta: &Value) -> Result<()> {
        let mut idx = self.load_or_rebuild_index()?;
        let mut data = serde_json::to_vec(meta)?;
        data.push(b'\n');
        let (_, end_offset) = self.append_raw_line(&data)?;
        idx.file_bytes = end_offset;
        idx.updated_ms = crate::runtime::now_ms();
        let _ = self.save_index(&idx);
        Ok(())
    }

    /// Legacy batch turn append (preserved for compatibility with existing callers/tests).
    pub fn append(&self, messages: &[Value]) -> Result<()> {
        let mut idx = self.load_or_rebuild_index()?;
        let mut data = serde_json::to_vec(messages)?;
        data.push(b'\n');
        let (_, end_offset) = self.append_raw_line(&data)?;
        idx.file_bytes = end_offset;
        idx.next_seq += messages.len() as u64;
        idx.message_count += messages.len() as u64;
        for msg in messages {
            idx.active_tokens_est = idx
                .active_tokens_est
                .saturating_add(crate::context::estimate_message_tokens(msg));
        }
        idx.updated_ms = crate::runtime::now_ms();
        let _ = self.save_index(&idx);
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

/// Renders one conversation record (a turn or group of messages) as display lines.
///
/// Provider-internal fields (`_`-prefixed) are omitted so history stays
/// readable and cheap enough to include in a prompt.
pub fn render_turn(turn: &[Value], max_text: usize) -> Vec<String> {
    let mut calls: BTreeMap<String, String> = BTreeMap::new();
    let mut skills_used: BTreeSet<String> = BTreeSet::new();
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
    let mut pending_turn: Vec<Value> = Vec::new();
    let flush_pending = |pending: &mut Vec<Value>, turn: &mut usize, lines: &mut Vec<String>| {
        if !pending.is_empty() {
            *turn += 1;
            lines.extend(render_turn(pending, max_text));
            lines.push(format!("--- turn {turn}"));
            pending.clear();
        }
    };
    for raw in text.lines() {
        match serde_json::from_str::<Vec<Value>>(raw) {
            Ok(messages) => {
                flush_pending(&mut pending_turn, &mut turn, &mut lines);
                turn += 1;
                lines.extend(render_turn(&messages, max_text));
                lines.push(format!("--- turn {turn}"));
            }
            Err(_) => match serde_json::from_str::<Value>(raw) {
                Ok(obj) if obj["type"].as_str() == Some("message") => {
                    if let Some(msg) = obj.get("message") {
                        if msg["role"].as_str() == Some("user") && !pending_turn.is_empty() {
                            flush_pending(&mut pending_turn, &mut turn, &mut lines);
                        }
                        pending_turn.push(msg.clone());
                    }
                }
                Ok(obj) if obj["type"].as_str() == Some("compaction") => {
                    flush_pending(&mut pending_turn, &mut turn, &mut lines);
                    let before = obj["tokens_before"].as_u64().unwrap_or(0);
                    let after = obj["tokens_after"].as_u64().unwrap_or(0);
                    lines.push(format!(
                        "[compaction: {before} -> {after} tokens] {}",
                        truncate_chars(&collapse(obj["summary"].as_str().unwrap_or("")), max_text)
                    ));
                }
                Ok(obj) if obj["type"].as_str().is_some() => {}
                Ok(event) if event["state"].is_string() => {
                    flush_pending(&mut pending_turn, &mut turn, &mut lines);
                    lines.push(render_event(&event));
                }
                _ => {
                    flush_pending(&mut pending_turn, &mut turn, &mut lines);
                    lines.push(format!("[unparsed record] {}", truncate_chars(raw, 200)));
                }
            },
        }
    }
    flush_pending(&mut pending_turn, &mut turn, &mut lines);
    lines
}

fn modified_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Lists active conversation records in `root` (tool logs and locks excluded), sorted by name.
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

/// Lists all conversation records for Dreaming: archived daily sessions (oldest
/// first under `archive/<day>/<name>.jsonl`) followed by active `<name>.jsonl`.
pub fn list_all_for_dreaming(root: &Path) -> Result<Vec<Entry>> {
    let mut records = Vec::new();
    let archive_root = root.join("archive");
    if let Ok(days) = fs::read_dir(&archive_root) {
        let mut day_dirs: Vec<String> = days
            .flatten()
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                meta.is_dir()
                    .then(|| e.file_name().to_string_lossy().into_owned())
            })
            .collect();
        day_dirs.sort();
        for day in day_dirs {
            let day_path = archive_root.join(&day);
            for mut entry in list(&day_path)? {
                entry.name = format!("archive/{day}/{}", entry.name);
                records.push(entry);
            }
        }
    }
    records.extend(list(root)?);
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

/// Reads complete records starting at `offset`, within a page byte budget.
///
/// Supports both legacy JSON-array lines and v0.6.0 incremental `{"type":"message"}`
/// lines while skipping compaction/meta records so Dreaming always sees raw
/// experience without duplicating compaction summaries.
///
/// When `stopped` is set the caller must not advance past `next`: a malformed
/// or truncated record is preserved for inspection instead of being skipped.
pub fn read_turns(root: &Path, name: &str, offset: u64, budget: usize) -> Result<Tail> {
    if !is_record_file(name) || name.contains("..") || Path::new(name).is_absolute() {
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
    let mut current_group: Vec<Value> = Vec::new();
    let mut rendered_budget_used = 0usize;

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
        let has_any = !tail.turns.is_empty() || !current_group.is_empty();
        if has_any && rendered_budget_used.saturating_add(read) > budget {
            break;
        }
        if read as u64 > MAX_LINE_BYTES {
            tail.stopped = Some(format!(
                "record at byte {consumed} exceeds the record limit"
            ));
            break;
        }
        match parse_jsonl_line(&line, consumed) {
            Ok(ParsedLine::LegacyTurn(turn)) => {
                if !current_group.is_empty() {
                    tail.turns.push(std::mem::take(&mut current_group));
                }
                tail.turns.push(turn);
                rendered_budget_used = rendered_budget_used.saturating_add(read);
            }
            Ok(ParsedLine::Message { message, .. }) => {
                if message["role"].as_str() == Some("user") && !current_group.is_empty() {
                    tail.turns.push(std::mem::take(&mut current_group));
                }
                current_group.push(message);
                rendered_budget_used = rendered_budget_used.saturating_add(read);
            }
            Ok(ParsedLine::Compaction(_)) | Ok(ParsedLine::Meta) => {
                // Skip derived compaction records and metadata; Dreaming reads raw history.
            }
            Err(_) => {
                tail.stopped = Some(format!(
                    "record at byte {consumed} is malformed; left for manual repair"
                ));
                break;
            }
        }
        consumed += read as u64;
        if rendered_budget_used >= budget && (!tail.turns.is_empty() || !current_group.is_empty()) {
            break;
        }
    }
    if !current_group.is_empty() {
        tail.turns.push(current_group);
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
        assert!(is_record_file("archive/2026-12-09/demo.jsonl"));
        assert!(!is_record_file("demo.tools.jsonl"));
        assert!(is_tool_file("demo.tools.jsonl"));
        assert!(!is_tool_file("demo.jsonl"));
        assert!(!is_record_file(".jsonl"));
        assert!(!is_record_file("notes.md"));
        assert!(!is_record_file("demo.index.json"));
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
    fn compaction_records_preserve_raw_history_and_rebuild_active_context() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::open(d.path(), "compact").unwrap();
        let r1 = s
            .append_message(&json!({"role":"user","content":"turn 1","_at":1}), None)
            .unwrap();
        let r2 = s
            .append_message(&json!({"role":"assistant","content":"ans 1","_at":2}), None)
            .unwrap();
        let r3 = s
            .append_message(&json!({"role":"user","content":"turn 2","_at":3}), None)
            .unwrap();
        let mut comp = CompactionRecord {
            seq: 0,
            ts_ms: 4,
            record_offset: 0,
            compacted_from_seq: r1.seq,
            compacted_to_seq: r2.seq,
            compacted_from_offset: r1.start_offset,
            compacted_to_offset: r2.end_offset,
            kept_from_seq: r3.seq,
            kept_from_offset: r3.start_offset,
            summary: "Completed turn 1.".into(),
            tokens_before: 5000,
            tokens_after: 1000,
            provider: "deepseek".into(),
            model: "deepseek-chat".into(),
            reason: "threshold".into(),
            activated_skills: vec![],
        };
        s.append_compaction(&mut comp).unwrap();
        s.append_message(&json!({"role":"assistant","content":"ans 2","_at":5}), None)
            .unwrap();

        // Active context contains compaction summary + kept message r3 + new message ans 2.
        let active = s.load_active_context().unwrap();
        assert_eq!(active.compaction_count, 1);
        assert_eq!(active.messages.len(), 2);
        assert_eq!(active.messages[0].message["content"], "turn 2");
        assert_eq!(active.messages[1].message["content"], "ans 2");

        // Deleting the index sidecar rebuilds identically from the append-only JSONL.
        fs::remove_file(index_path_for(s.path())).unwrap();
        let rebuilt = s.load_active_context().unwrap();
        assert_eq!(rebuilt.compaction_count, 1);
        assert_eq!(rebuilt.messages.len(), 2);
        assert_eq!(
            rebuilt.compaction.as_ref().unwrap().summary,
            "Completed turn 1."
        );

        // Raw history for Dreaming still contains ALL raw messages (turn 1, ans 1, turn 2, ans 2)
        // and skips the compaction summary.
        let raw = read_turns(d.path(), "compact.jsonl", 0, 65_536).unwrap();
        assert_eq!(raw.turns.len(), 2);
        assert_eq!(raw.turns[0][0]["content"], "turn 1");
        assert_eq!(raw.turns[1][0]["content"], "turn 2");
    }

    #[test]
    fn no_fixed_20_turn_truncation_when_loading_uncompacted_session() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::open(d.path(), "many").unwrap();
        for i in 0..35 {
            s.append_message(
                &json!({"role":"user","content":format!("msg {i}"),"_at":i as u64}),
                None,
            )
            .unwrap();
        }
        let msgs = s.load().unwrap();
        assert_eq!(msgs.len(), 35);
        assert_eq!(msgs[0]["content"], "msg 0");
        assert_eq!(msgs[34]["content"], "msg 34");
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
