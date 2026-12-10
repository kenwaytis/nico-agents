//! `bash`: fresh non-interactive Bash execution with Unix process-group cleanup,
//! timeout, runtime cancellation, environment auditing, and bounded output.
//!
//! Modelled after Pi's `bash.ts`, `output-accumulator.ts`, `shell.ts`, and
//! `child-process.ts`:
//! - Each call spawns a brand-new non-interactive shell (`bash -c <command>`)
//!   with the workspace as its working directory and no persistent shell state.
//! - Runs the child in its own Unix process group (`process_group(0)`) so
//!   timeout, Dreaming cancellation, and runtime shutdown while the shell is
//!   running terminate the shell and descendants remaining in its process group
//!   via `kill(-pgid, SIGKILL)`. On normal shell exit, the guard is disarmed
//!   immediately after reaping the shell (avoiding PID/PGID reuse races) and
//!   inherited pipe readers are closed after the idle grace window or timeout;
//!   background processes intentionally spawned with `&` that outlive a
//!   normally-exited shell (or descendants detached via `setsid()`/`setpgid()`)
//!   are not forcefully killed by Nico (under systemd, stopping the service
//!   unit cleans up the cgroup).
//! - Streams combined stdout + stderr into a rolling tail buffer capped at
//!   2000 lines / 32 KiB; when truncated, spills the full output to a private
//!   (`0o600`) temporary file (up to 10 MiB, bounded ring + stale cleanup) so
//!   the model can inspect it with `read`.
//! - Strips known API keys and Nico secret env vars from the child environment.

use super::{
    Store, ToolOutput, text_arg,
    truncate::{DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES, TruncatedBy, format_size, truncate_tail},
};
use crate::runtime::{Activity, now_ms};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    collections::{HashSet, VecDeque},
    env,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};
use tokio::{io::AsyncReadExt, process::Command};

pub const DEFAULT_TIMEOUT_SECS: f64 = 120.0;
pub const MAX_TIMEOUT_SECS: f64 = 600.0;
/// Cap on the full-output temp file saved on disk so a runaway command cannot
/// exhaust a VPS disk before timing out.
const MAX_TEMP_OUTPUT_BYTES: usize = 10 * 1024 * 1024;
/// Maximum number of spilled temp files kept by one Nico process.
const MAX_RETAINED_TEMP_FILES: usize = 16;
/// Stale `nico-bash-*.log` files older than 24 hours are pruned on new spills.
const STALE_TEMP_FILE_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// Post-exit idle grace window for inherited stdout/stderr pipes held open by
/// detached descendants (matching Pi's `EXIT_STDIO_GRACE_MS`).
const EXIT_STDIO_GRACE_MS: u64 = 100;
/// Hard cap for draining pipes after a timeout kill (guards against descendants
/// that detached via `setsid()` and keep writing to inherited pipes).
const TIMEOUT_PIPE_DRAIN_MS: u64 = 250;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn active_children() -> &'static Mutex<HashSet<u32>> {
    static CHILDREN: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();
    CHILDREN.get_or_init(|| Mutex::new(HashSet::new()))
}

fn tracked_temp_files() -> &'static Mutex<VecDeque<PathBuf>> {
    static TEMP_FILES: OnceLock<Mutex<VecDeque<PathBuf>>> = OnceLock::new();
    TEMP_FILES.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn register_child(pid: u32) {
    if pid > 1 {
        active_children()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(pid);
    }
}

fn unregister_child(pid: u32) {
    active_children()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&pid);
}

fn track_temp_file(path: PathBuf) {
    let evicted = {
        let mut ring = tracked_temp_files()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        ring.push_back(path);
        let mut old = Vec::new();
        while ring.len() > MAX_RETAINED_TEMP_FILES {
            if let Some(p) = ring.pop_front() {
                old.push(p);
            }
        }
        old
    };
    for path in evicted {
        let _ = fs::remove_file(path);
    }
}

fn prune_stale_temp_files(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !((name_str.starts_with("nico-bash-") && name_str.ends_with(".log"))
            || (name_str.starts_with("nico-web-") && name_str.ends_with(".md")))
        {
            continue;
        }
        let path = entry.path();
        // Never follow symlinks when pruning temp files.
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if now
            .duration_since(modified)
            .is_ok_and(|age| age > STALE_TEMP_FILE_AGE)
        {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Spills a large single-operation tool output to a private (`0o600`) temporary
/// file tracked by the process ring so the agent can inspect it via `read`.
pub(crate) fn spill_text_file(prefix: &str, ext: &str, content: &[u8]) -> Option<PathBuf> {
    let dir = env::temp_dir();
    prune_stale_temp_files(&dir);
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!(
        "{prefix}-{}-{}-{seq}.{ext}",
        std::process::id(),
        now_ms()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&path).ok()?;
    let capped = &content[..content.len().min(MAX_TEMP_OUTPUT_BYTES)];
    if file.write_all(capped).is_err() {
        let _ = fs::remove_file(&path);
        return None;
    }
    drop(file);
    track_temp_file(path.clone());
    Some(path)
}

/// Removes all spilled bash temp files created by this process. Called during
/// runtime shutdown so long-lived services leave no orphaned logs behind.
pub fn cleanup_temp_files() {
    let paths: Vec<PathBuf> = tracked_temp_files()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .drain(..)
        .collect();
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

/// Kills every currently tracked bash process group. Called during runtime
/// shutdown (SIGTERM / Ctrl-C) so tracked child process groups do not outlive
/// Nico.
pub fn kill_all_children() {
    let pids: Vec<u32> = active_children()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .drain()
        .collect();
    for pid in pids {
        kill_process_group(pid);
    }
}

#[cfg(unix)]
pub fn kill_process_group(pid: u32) {
    let Ok(pgid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if pgid <= 1 {
        return;
    }
    #[cfg(target_os = "macos")]
    unsafe {
        // Reduce the macOS group-signal race where a killed child wakes its
        // shell before the shell receives SIGKILL (Pi #11252).
        let _ = libc::kill(-pgid, libc::SIGSTOP);
    }
    // Always signal the process group (`-pgid`) rather than falling back to
    // single-PID `kill(pgid, SIGKILL)`: `process_group(0)` guarantees PGID ==
    // PID for the spawned shell, and avoiding the single-PID fallback prevents
    // signalling an unrelated process if `ESRCH` occurs after group exit.
    unsafe {
        let _ = libc::kill(-pgid, libc::SIGKILL);
    }
}

#[cfg(not(unix))]
pub fn kill_process_group(_pid: u32) {}

/// RAII guard that ensures a spawned shell's process group is killed and
/// untracked if the future is dropped (cancellation, task abort, panic).
///
/// Must be disarmed immediately after `child.wait()` reaps the process so we
/// never signal a PID/PGID that the OS could subsequently reuse.
struct ProcessGroupGuard {
    pid: u32,
    active: bool,
}

impl ProcessGroupGuard {
    fn new(pid: u32) -> Self {
        register_child(pid);
        Self {
            pid,
            active: pid > 1,
        }
    }

    fn kill_now(&mut self) {
        if self.active {
            kill_process_group(self.pid);
            unregister_child(self.pid);
            self.active = false;
        }
    }

    fn disarm(&mut self) {
        if self.active {
            unregister_child(self.pid);
            self.active = false;
        }
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

fn resolve_shell() -> &'static str {
    if Path::new("/bin/bash").is_file() {
        "/bin/bash"
    } else if Path::new("/usr/bin/bash").is_file() {
        "/usr/bin/bash"
    } else {
        "bash"
    }
}

/// True when an environment variable name looks like an API key or Nico/channel
/// secret that should not be exposed to child shells by default.
pub fn is_sensitive_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "DEEPSEEK_API_KEY"
            | "OPENAI_API_KEY"
            | "OPENAI_ACCESS_TOKEN"
            | "OPENAI_REFRESH_TOKEN"
            | "ANTHROPIC_API_KEY"
            | "GEMINI_API_KEY"
            | "GOOGLE_API_KEY"
            | "ILINK_BOT_TOKEN"
            | "ILINK_TOKEN"
    ) {
        return true;
    }
    if (upper.starts_with("NICO_") || upper.starts_with("ILINK_"))
        && (upper.contains("KEY")
            || upper.contains("TOKEN")
            || upper.contains("SECRET")
            || upper.contains("PASSWORD")
            || upper.contains("CREDENTIAL"))
    {
        return true;
    }
    false
}

/// Builds the audited environment inherited by `bash` subprocesses.
pub fn audited_env() -> Vec<(String, String)> {
    env::vars().filter(|(k, _)| !is_sensitive_env(k)).collect()
}

fn parse_timeout(args: &Value) -> Result<f64> {
    match args.get("timeout") {
        None | Some(Value::Null) => Ok(DEFAULT_TIMEOUT_SECS),
        Some(value) => {
            let Some(secs) = value.as_f64() else {
                bail!("argument `timeout` must be a number of seconds");
            };
            if !secs.is_finite() || secs <= 0.0 {
                bail!("argument `timeout` must be a positive finite number of seconds");
            }
            if secs > MAX_TIMEOUT_SECS {
                bail!("argument `timeout` exceeds the maximum of {MAX_TIMEOUT_SECS} seconds");
            }
            Ok(secs)
        }
    }
}

// --- Bounded streaming output accumulator ----------------------------------

enum TempFileState {
    None,
    Open {
        path: PathBuf,
        file: File,
        written: usize,
        capped: bool,
    },
    Failed(String),
}

struct OutputAccumulator {
    max_lines: usize,
    max_bytes: usize,
    max_rolling_bytes: usize,
    raw_chunks: Vec<Vec<u8>>,
    utf8_pending: Vec<u8>,
    tail: String,
    tail_starts_at_line_boundary: bool,
    total_raw_bytes: usize,
    total_decoded_bytes: usize,
    completed_lines: usize,
    total_lines: usize,
    current_line_bytes: usize,
    has_open_line: bool,
    temp: TempFileState,
}

impl OutputAccumulator {
    fn new(max_lines: usize, max_bytes: usize) -> Self {
        Self {
            max_lines,
            max_bytes,
            max_rolling_bytes: (max_bytes * 2).max(1),
            raw_chunks: Vec::new(),
            utf8_pending: Vec::new(),
            tail: String::new(),
            tail_starts_at_line_boundary: true,
            total_raw_bytes: 0,
            total_decoded_bytes: 0,
            completed_lines: 0,
            total_lines: 0,
            current_line_bytes: 0,
            has_open_line: false,
            temp: TempFileState::None,
        }
    }

    fn append(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.total_raw_bytes = self.total_raw_bytes.saturating_add(data.len());
        let decoded = self.decode_streaming_utf8(data);
        if !decoded.is_empty() {
            let clean = sanitize_output(&decoded);
            self.append_decoded(&clean);
        }

        if matches!(self.temp, TempFileState::Open { .. }) || self.should_use_temp_file() {
            self.write_temp(data);
        } else {
            self.raw_chunks.push(data.to_vec());
        }
    }

    /// Streaming UTF-8 decoder that carries up to 3 incomplete trailing bytes
    /// across chunk reads so multi-byte characters are never corrupted at pipe
    /// buffer boundaries.
    fn decode_streaming_utf8(&mut self, data: &[u8]) -> String {
        let mut owned = Vec::new();
        let slice: &[u8] = if self.utf8_pending.is_empty() {
            data
        } else {
            owned.reserve(self.utf8_pending.len() + data.len());
            owned.extend_from_slice(&self.utf8_pending);
            owned.extend_from_slice(data);
            self.utf8_pending.clear();
            &owned
        };

        let mut out = String::new();
        let mut rest = slice;
        while !rest.is_empty() {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(error) => {
                    let valid_up_to = error.valid_up_to();
                    if valid_up_to > 0
                        && let Ok(valid) = std::str::from_utf8(&rest[..valid_up_to])
                    {
                        out.push_str(valid);
                    }
                    if let Some(err_len) = error.error_len() {
                        out.push('\u{FFFD}');
                        rest = &rest[valid_up_to + err_len..];
                    } else {
                        // Incomplete multi-byte sequence at the end of this chunk.
                        self.utf8_pending.extend_from_slice(&rest[valid_up_to..]);
                        break;
                    }
                }
            }
        }
        out
    }

    fn flush_pending_utf8(&mut self) {
        if !self.utf8_pending.is_empty() {
            let leftover = std::mem::take(&mut self.utf8_pending);
            let clean = sanitize_output(&String::from_utf8_lossy(&leftover));
            self.append_decoded(&clean);
        }
    }

    fn append_decoded(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let bytes = text.len();
        self.total_decoded_bytes = self.total_decoded_bytes.saturating_add(bytes);
        self.tail.push_str(text);
        if self.tail.len() > self.max_rolling_bytes * 2 {
            self.trim_tail();
        }

        let mut newlines = 0usize;
        let mut last_nl = None;
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                newlines += 1;
                last_nl = Some(i);
            }
        }
        if newlines == 0 {
            self.current_line_bytes = self.current_line_bytes.saturating_add(bytes);
            self.has_open_line = true;
        } else {
            self.completed_lines = self.completed_lines.saturating_add(newlines);
            let rest = &text[last_nl.unwrap() + 1..];
            self.current_line_bytes = rest.len();
            self.has_open_line = !rest.is_empty();
        }
        self.total_lines = self.completed_lines + usize::from(self.has_open_line);
    }

    fn trim_tail(&mut self) {
        if self.tail.len() <= self.max_rolling_bytes {
            return;
        }
        let mut start = self.tail.len() - self.max_rolling_bytes;
        while start < self.tail.len() && !self.tail.is_char_boundary(start) {
            start += 1;
        }
        self.tail_starts_at_line_boundary = if start == 0 {
            self.tail_starts_at_line_boundary
        } else {
            self.tail.as_bytes()[start - 1] == b'\n'
        };
        self.tail.drain(..start);
    }

    fn should_use_temp_file(&self) -> bool {
        self.total_raw_bytes > self.max_bytes
            || self.total_decoded_bytes > self.max_bytes
            || self.total_lines > self.max_lines
    }

    fn ensure_temp_file(&mut self) {
        if !matches!(self.temp, TempFileState::None) {
            return;
        }
        let dir = env::temp_dir();
        prune_stale_temp_files(&dir);
        let chunks = std::mem::take(&mut self.raw_chunks);

        let mut opened: Option<(PathBuf, File)> = None;
        let mut last_err = String::new();
        for _ in 0..4 {
            let path = dir.join(format!(
                "nico-bash-{}-{}-{}.log",
                std::process::id(),
                now_ms(),
                TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(file) => {
                    opened = Some((path, file));
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_err = error.to_string();
                    continue;
                }
                Err(error) => {
                    last_err = error.to_string();
                    break;
                }
            }
        }

        let Some((path, mut file)) = opened else {
            self.temp = TempFileState::Failed(last_err);
            return;
        };

        let mut written = 0usize;
        let mut capped = false;
        for chunk in chunks {
            let allow = MAX_TEMP_OUTPUT_BYTES.saturating_sub(written);
            if allow == 0 {
                capped = true;
                break;
            }
            let slice = &chunk[..chunk.len().min(allow)];
            if let Err(error) = file.write_all(slice) {
                let _ = fs::remove_file(&path);
                self.temp = TempFileState::Failed(error.to_string());
                return;
            }
            written += slice.len();
            if slice.len() < chunk.len() {
                capped = true;
                break;
            }
        }
        track_temp_file(path.clone());
        self.temp = TempFileState::Open {
            path,
            file,
            written,
            capped,
        };
    }

    fn write_temp(&mut self, data: &[u8]) {
        self.ensure_temp_file();
        let failed = match &mut self.temp {
            TempFileState::Open {
                path,
                file,
                written,
                capped,
            } => {
                let allow = MAX_TEMP_OUTPUT_BYTES.saturating_sub(*written);
                if allow == 0 {
                    *capped = true;
                    None
                } else {
                    let slice = &data[..data.len().min(allow)];
                    if slice.len() < data.len() {
                        *capped = true;
                    }
                    match file.write_all(slice) {
                        Ok(()) => {
                            *written += slice.len();
                            None
                        }
                        Err(error) => {
                            let _ = fs::remove_file(path);
                            Some(error.to_string())
                        }
                    }
                }
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.temp = TempFileState::Failed(err);
        }
    }

    fn retained_text(&self) -> &str {
        let clipped = if self.tail_starts_at_line_boundary {
            self.tail.as_str()
        } else if let Some(pos) = self.tail.find('\n') {
            &self.tail[pos + 1..]
        } else {
            self.tail.as_str()
        };
        if clipped.trim().is_empty() {
            self.tail.as_str()
        } else {
            clipped
        }
    }

    fn finish_and_format(&mut self, empty_text: &str) -> String {
        self.flush_pending_utf8();
        let truncated =
            self.total_lines > self.max_lines || self.total_decoded_bytes > self.max_bytes;
        if truncated {
            self.ensure_temp_file();
        }
        let temp_note = match &mut self.temp {
            TempFileState::Open {
                path, file, capped, ..
            } => {
                let _ = file.flush();
                if *capped {
                    format!(
                        "Full output (first {} saved): {}",
                        format_size(MAX_TEMP_OUTPUT_BYTES),
                        path.display()
                    )
                } else {
                    format!("Full output: {}", path.display())
                }
            }
            TempFileState::Failed(err) => format!("Could not save full output: {err}"),
            TempFileState::None => String::new(),
        };

        let mut tail_res = truncate_tail(self.retained_text(), self.max_lines, self.max_bytes);
        tail_res.truncated = truncated;
        if truncated && tail_res.truncated_by.is_none() {
            tail_res.truncated_by = Some(if self.total_decoded_bytes > self.max_bytes {
                TruncatedBy::Bytes
            } else {
                TruncatedBy::Lines
            });
        }
        tail_res.total_lines = self.total_lines;
        tail_res.total_bytes = self.total_decoded_bytes;

        let mut text = if tail_res.content.is_empty() {
            empty_text.to_owned()
        } else {
            tail_res.content
        };

        if tail_res.truncated {
            let start_line = tail_res.total_lines.saturating_sub(tail_res.output_lines) + 1;
            let end_line = tail_res.total_lines;
            let note = if tail_res.last_line_partial {
                format!(
                    "\n\n[Showing last {} of line {start_line} (line is {}). {temp_note}]",
                    format_size(tail_res.output_bytes),
                    format_size(self.current_line_bytes)
                )
            } else if tail_res.truncated_by == Some(TruncatedBy::Lines) {
                format!(
                    "\n\n[Showing lines {start_line}-{end_line} of {}. {temp_note}]",
                    tail_res.total_lines
                )
            } else {
                format!(
                    "\n\n[Showing lines {start_line}-{end_line} of {} ({} limit). {temp_note}]",
                    tail_res.total_lines,
                    format_size(self.max_bytes)
                )
            };
            text.push_str(&note);
        }
        text
    }
}

/// Strips NUL and non-whitespace ASCII control bytes from shell output so tool
/// responses stay clean UTF-8 text.
fn sanitize_output(input: &str) -> String {
    input
        .chars()
        .filter(|&c| {
            !matches!(c, '\u{0000}'..='\u{0008}' | '\u{000b}' | '\u{000c}' | '\u{000e}'..='\u{001f}')
        })
        .collect()
}

fn append_status(text: String, status: &str) -> String {
    if text.is_empty() {
        status.to_owned()
    } else {
        format!("{text}\n\n{status}")
    }
}

fn format_timeout_secs(secs: f64) -> String {
    if (secs.fract()).abs() < f64::EPSILON {
        format!("{}", secs as u64)
    } else {
        format!("{secs:.1}")
    }
}

async fn drain_pipe<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    acc: Arc<Mutex<OutputAccumulator>>,
    notify: Arc<tokio::sync::Notify>,
) {
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                acc.lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .append(&buf[..n]);
                notify.notify_waiters();
            }
        }
    }
}

pub async fn execute(
    store: &Store,
    args: &Value,
    cancel: Option<&(Activity, u64)>,
) -> Result<ToolOutput> {
    let command = text_arg(args, "command")?;
    let timeout_secs = parse_timeout(args)?;

    if !store.workspace.is_dir() {
        bail!(
            "working directory does not exist: {}",
            store.workspace.display()
        );
    }

    if let Some((activity, mark)) = cancel
        && activity.mark() != *mark
    {
        return Err(crate::runtime::RunCancelled.into());
    }

    let shell = resolve_shell();
    let mut cmd = Command::new(shell);
    cmd.arg("-c")
        .arg(command)
        .current_dir(&store.workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .envs(audited_env())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }

    let started_at = tokio::time::Instant::now();
    let hard_deadline = started_at + Duration::from_secs_f64(timeout_secs);

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn `{shell}`"))?;
    let pid = child.id().unwrap_or(0);
    let mut guard = ProcessGroupGuard::new(pid);

    let acc = Arc::new(Mutex::new(OutputAccumulator::new(
        DEFAULT_MAX_LINES,
        DEFAULT_MAX_BYTES,
    )));
    let pipe_activity = Arc::new(tokio::sync::Notify::new());

    let stdout_task = child
        .stdout
        .take()
        .map(|out| tokio::spawn(drain_pipe(out, acc.clone(), pipe_activity.clone())));
    let stderr_task = child
        .stderr
        .take()
        .map(|err| tokio::spawn(drain_pipe(err, acc.clone(), pipe_activity.clone())));

    let deadline = tokio::time::sleep_until(hard_deadline);
    tokio::pin!(deadline);

    enum WaitOutcome {
        Exited(std::io::Result<std::process::ExitStatus>),
        TimedOut,
        Cancelled,
    }

    let outcome = match cancel {
        None => {
            tokio::select! {
                status = child.wait() => WaitOutcome::Exited(status),
                _ = &mut deadline => WaitOutcome::TimedOut,
            }
        }
        Some((activity, mark)) => {
            tokio::select! {
                status = child.wait() => WaitOutcome::Exited(status),
                _ = &mut deadline => WaitOutcome::TimedOut,
                _ = activity.wait_change(*mark) => WaitOutcome::Cancelled,
            }
        }
    };

    match outcome {
        WaitOutcome::Cancelled => {
            // Kill the process group BEFORE reaping `child` so `pid` cannot be
            // reused by the OS before the signal is delivered.
            guard.kill_now();
            let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            Err(crate::runtime::RunCancelled.into())
        }
        WaitOutcome::TimedOut => {
            guard.kill_now();
            let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
            let drain_deadline =
                tokio::time::Instant::now() + Duration::from_millis(TIMEOUT_PIPE_DRAIN_MS);
            let _ = finish_pipe_tasks(
                stdout_task,
                stderr_task,
                &pipe_activity,
                drain_deadline,
                None,
            )
            .await;
            let text = acc
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .finish_and_format("");
            let msg = format!(
                "Command timed out after {} seconds",
                format_timeout_secs(timeout_secs)
            );
            Ok(ToolOutput::error(append_status(text, &msg)))
        }
        WaitOutcome::Exited(status_res) => {
            // `child.wait()` already reaped `pid`; disarm the guard immediately
            // so we can never signal a reused PID/PGID during pipe draining.
            guard.disarm();
            let status = status_res.context("failed waiting for bash process")?;
            let exit_code = status.code().unwrap_or_else(|| {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    status.signal().map(|s| 128 + s).unwrap_or(1)
                }
                #[cfg(not(unix))]
                {
                    1
                }
            });
            let shell_exited_secs = started_at.elapsed().as_secs_f64();

            // Wait for stdout/stderr pipes to finish draining, bounded both by
            // the post-exit idle grace window and by the overall command
            // timeout + cancellation signal.
            let drain = finish_pipe_tasks(
                stdout_task,
                stderr_task,
                &pipe_activity,
                hard_deadline,
                cancel,
            )
            .await;

            match drain {
                PipeDrainOutcome::Cancelled => {
                    return Err(crate::runtime::RunCancelled.into());
                }
                PipeDrainOutcome::TimedOut => {
                    let text = acc
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .finish_and_format("");
                    let msg = format!(
                        "Command timed out after {} seconds. The shell exited with code {exit_code} after {:.1} seconds, but background processes kept writing to inherited stdout/stderr until the timeout.",
                        format_timeout_secs(timeout_secs),
                        shell_exited_secs
                    );
                    return Ok(ToolOutput::error(append_status(text, &msg)));
                }
                PipeDrainOutcome::Completed | PipeDrainOutcome::IdleGrace => {}
            }

            let text = acc
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .finish_and_format("(no output)");

            if exit_code != 0 {
                Ok(ToolOutput::error(append_status(
                    text,
                    &format!("Command exited with code {exit_code}"),
                )))
            } else {
                Ok(ToolOutput::text(text))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PipeDrainOutcome {
    Completed,
    IdleGrace,
    TimedOut,
    Cancelled,
}

async fn finish_pipe_tasks(
    stdout_task: Option<tokio::task::JoinHandle<()>>,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
    notify: &tokio::sync::Notify,
    hard_deadline: tokio::time::Instant,
    cancel: Option<&(Activity, u64)>,
) -> PipeDrainOutcome {
    let mut handles: Vec<tokio::task::JoinHandle<()>> =
        [stdout_task, stderr_task].into_iter().flatten().collect();
    if handles.is_empty() {
        return PipeDrainOutcome::Completed;
    }
    let abort_all = |handles: Vec<tokio::task::JoinHandle<()>>| {
        for handle in handles {
            handle.abort();
        }
    };
    let join_all = async {
        for handle in &mut handles {
            let _ = handle.await;
        }
    };
    let hard_sleep = tokio::time::sleep_until(hard_deadline);
    tokio::pin!(join_all);
    tokio::pin!(hard_sleep);

    loop {
        let idle = tokio::time::sleep(Duration::from_millis(EXIT_STDIO_GRACE_MS));
        let outcome = match cancel {
            None => {
                tokio::select! {
                    _ = &mut join_all => Some(PipeDrainOutcome::Completed),
                    _ = notify.notified() => None,
                    _ = &mut hard_sleep => Some(PipeDrainOutcome::TimedOut),
                    _ = idle => Some(PipeDrainOutcome::IdleGrace),
                }
            }
            Some((activity, mark)) => {
                tokio::select! {
                    _ = &mut join_all => Some(PipeDrainOutcome::Completed),
                    _ = notify.notified() => None,
                    _ = &mut hard_sleep => Some(PipeDrainOutcome::TimedOut),
                    _ = activity.wait_change(*mark) => Some(PipeDrainOutcome::Cancelled),
                    _ = idle => Some(PipeDrainOutcome::IdleGrace),
                }
            }
        };
        if let Some(done) = outcome {
            if done != PipeDrainOutcome::Completed {
                abort_all(handles);
            }
            return done;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_utf8_preserves_multibyte_chars_across_chunks() {
        let mut acc = OutputAccumulator::new(DEFAULT_MAX_LINES, DEFAULT_MAX_BYTES);
        let bytes = "你好世界测试".as_bytes();
        // Split right inside a 3-byte UTF-8 sequence.
        acc.append(&bytes[..2]);
        acc.append(&bytes[2..5]);
        acc.append(&bytes[5..]);
        let text = acc.finish_and_format("(no output)");
        assert_eq!(text, "你好世界测试");
    }
}
