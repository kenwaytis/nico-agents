//! The runtime status document.
//!
//! A running receiver keeps one small JSON file up to date so `nico status` can
//! say whether WeChat is actually connected instead of guessing from the
//! presence of a credential. It is an ordinary document in the runtime state
//! directory — no socket, no IPC, no management API.
//!
//! Two properties matter more than freshness:
//!
//! * **Ownership.** The record names a PID, but a PID is only unique while it
//!   lives: after a reboot or a crash the number can belong to something else.
//!   The record therefore also stores the kernel boot id and the process start
//!   time from `/proc`, and a reader believes it only when both still match.
//! * **Cheapness.** Writes happen on state changes immediately and on polling
//!   progress at most once per [`HEARTBEAT`], never on a timer when nothing
//!   happens, and they are atomic but deliberately not `fsync`ed: a lost
//!   heartbeat is not a lost fact, while an `fsync` twice a minute forever is
//!   real work for a status screen.

use crate::runtime::now_ms;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, Instant},
};

pub const FILE: &str = "runtime.json";
/// How stale a heartbeat may be before the reader stops believing it.
///
/// Four times the heartbeat interval, so a busy event loop or a slow long poll
/// never makes a live receiver look dead, while a killed one is reported as
/// history within a minute and a half.
pub const STALE_MS: u64 = 90_000;
/// Minimum spacing between routine (poll-progress) writes.
const HEARTBEAT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeState {
    pub pid: u32,
    pub started_ms: u64,
    pub updated_ms: u64,
    /// `starting`, `receiving`, `backoff`, `stopped`.
    pub phase: String,
    /// One short human-readable line about the phase.
    pub detail: String,
    pub last_poll_ms: u64,
    pub last_message_ms: u64,
    /// `unknown`, `bound` (credentials usable) or `expired`.
    pub channel: String,
    /// Kernel boot id when the record was written (Linux); empty elsewhere.
    pub boot_id: String,
    /// `/proc/<pid>/stat` field 22 when the record was written; 0 elsewhere.
    pub proc_start: u64,
}

impl RuntimeState {
    /// True when this record belongs to the process it names, on this boot, and
    /// its heartbeat is fresh. A stale record is history, never "running".
    pub fn is_live(&self, now: u64) -> bool {
        let fresh = now.saturating_sub(self.last_poll_ms.max(self.updated_ms)) < STALE_MS;
        self.phase != "stopped" && fresh && self.owns_process()
    }

    /// True when the PID still belongs to the process that wrote the record.
    ///
    /// On Linux the boot id catches a reboot and the process start time catches
    /// PID reuse, so both are required. A platform without `/proc` has neither,
    /// and there freshness alone has to stand in for identity: that cannot detect
    /// a reused PID, which is one reason the supported service platform is Linux.
    pub fn owns_process(&self) -> bool {
        if self.pid == 0 {
            return false;
        }
        let boot = boot_id();
        if boot.is_empty() {
            return true;
        }
        if self.boot_id != boot || self.proc_start == 0 {
            return false;
        }
        process_start_ticks(self.pid) == Some(self.proc_start)
    }
}

/// Keeps the freshness expression readable in `is_live`.
pub fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

pub fn load(home: &Path) -> Result<Option<RuntimeState>> {
    let path = path(home);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let value: Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        // A half-written or hand-edited file is not fatal: it means "unknown".
        Err(_) => return Ok(None),
    };
    Ok(Some(RuntimeState {
        pid: value["pid"].as_u64().unwrap_or(0) as u32,
        started_ms: value["started_ms"].as_u64().unwrap_or(0),
        updated_ms: value["updated_ms"].as_u64().unwrap_or(0),
        phase: value["phase"].as_str().unwrap_or("unknown").to_owned(),
        detail: value["detail"].as_str().unwrap_or("").to_owned(),
        last_poll_ms: value["last_poll_ms"].as_u64().unwrap_or(0),
        last_message_ms: value["last_message_ms"].as_u64().unwrap_or(0),
        channel: value["channel"].as_str().unwrap_or("unknown").to_owned(),
        boot_id: value["boot_id"].as_str().unwrap_or("").to_owned(),
        proc_start: value["proc_start"].as_u64().unwrap_or(0),
    }))
}

pub fn save(home: &Path, state: &RuntimeState) -> Result<()> {
    let value = json!({
        "version": 2,
        "pid": state.pid,
        "started_ms": state.started_ms,
        "updated_ms": state.updated_ms,
        "phase": state.phase,
        "detail": state.detail,
        "last_poll_ms": state.last_poll_ms,
        "last_message_ms": state.last_message_ms,
        "channel": state.channel,
        "boot_id": state.boot_id,
        "proc_start": state.proc_start,
    });
    std::fs::create_dir_all(home)?;
    write_atomic_volatile(home, FILE, &serde_json::to_vec_pretty(&value)?)
}

/// Atomic replacement without `fsync`.
///
/// The file is replaced by a rename in the same directory, so a reader never
/// sees a partial document. Durability is deliberately not requested: this is a
/// heartbeat that the next start recreates, and syncing it twice a minute would
/// be write amplification for no correctness gain.
fn write_atomic_volatile(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let temp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    // A crashed process with the same PID could have left a temporary file; it is
    // ours by construction, so it can be replaced instead of failing the write.
    let _ = std::fs::remove_file(&temp);
    let result = (|| -> Result<()> {
        let mut file = options
            .open(&temp)
            .with_context(|| format!("cannot create {}", temp.display()))?;
        file.write_all(bytes)?;
        // No `file.sync_all()` on purpose (see above); dropping closes it.
        drop(file);
        std::fs::rename(&temp, dir.join(name))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Records what the receiver is doing.
///
/// Phase changes are written immediately; poll progress is written at most once
/// per [`HEARTBEAT`], which bounds staleness without a timer thread.
#[derive(Debug)]
pub struct Recorder {
    home: PathBuf,
    state: RuntimeState,
    last_write: Option<Instant>,
    dirty: bool,
}

impl Recorder {
    /// Starts a record for this process and writes it immediately.
    pub fn start(home: &Path, channel: &str) -> Result<Self> {
        let now = now_ms();
        let state = RuntimeState {
            pid: std::process::id(),
            started_ms: now,
            updated_ms: now,
            phase: "starting".to_owned(),
            detail: String::new(),
            last_poll_ms: 0,
            last_message_ms: 0,
            channel: channel.to_owned(),
            boot_id: boot_id().to_owned(),
            proc_start: process_start_ticks(std::process::id()).unwrap_or(0),
        };
        save(home, &state)?;
        Ok(Self {
            home: home.to_path_buf(),
            state,
            last_write: Some(Instant::now()),
            dirty: false,
        })
    }

    pub fn state(&self) -> &RuntimeState {
        &self.state
    }

    /// Records a phase change. Phase changes are rare, so they are written at
    /// once: `status` should not lag behind a receiver that just started,
    /// backed off or stopped.
    pub fn phase(&mut self, phase: &str, detail: impl Into<String>) {
        let detail = detail.into();
        if self.state.phase != phase || self.state.detail != detail {
            self.state.phase = phase.to_owned();
            self.state.detail = detail;
            self.dirty = true;
            self.write_now();
        }
    }

    /// Records a successful poll; written at most once per heartbeat.
    pub fn polled(&mut self) {
        self.state.last_poll_ms = now_ms();
        self.state.channel = "bound".to_owned();
        self.dirty = true;
        self.flush();
    }

    /// Records an inbound message; written at most once per heartbeat.
    pub fn message(&mut self) {
        self.state.last_message_ms = now_ms();
        self.dirty = true;
        self.flush();
    }

    /// Writes when the heartbeat is due (routine progress).
    pub fn flush(&mut self) {
        let due = self
            .last_write
            .is_none_or(|written| written.elapsed() >= HEARTBEAT);
        if self.dirty && due {
            self.write_now();
        }
    }

    /// Marks a clean shutdown, so the next `status` does not report a ghost.
    pub fn finish(&mut self) {
        self.state.phase = "stopped".to_owned();
        self.state.detail = "receiver stopped".to_owned();
        self.dirty = true;
        self.write_now();
    }

    fn write_now(&mut self) {
        self.state.updated_ms = now_ms();
        if save(&self.home, &self.state).is_ok() {
            self.dirty = false;
            self.last_write = Some(Instant::now());
        }
    }
}

/// Kernel boot id, read once per process. Empty when the kernel does not expose
/// one (no `/proc`).
fn boot_id() -> &'static str {
    static BOOT: OnceLock<String> = OnceLock::new();
    BOOT.get_or_init(|| {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .map(|text| text.trim().to_owned())
            .unwrap_or_default()
    })
}

/// The identity of the current process: this boot's id and this process's start
/// time, as recorded in the runtime document.
pub fn self_identity() -> (String, u64) {
    (
        boot_id().to_owned(),
        process_start_ticks(std::process::id()).unwrap_or(0),
    )
}

/// Field 22 of `/proc/<pid>/stat`: the process start time in clock ticks since
/// boot. Together with the boot id this identifies a process uniquely.
fn process_start_ticks(pid: u32) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is in parentheses and may contain spaces and parentheses,
    // so the fields are counted from the last ')'. Field 3 is the first one after
    // that, which makes field 22 the 20th value.
    let tail = &text[text.rfind(')')? + 1..];
    tail.split_whitespace()
        .nth(19)
        .and_then(|value| value.parse().ok())
}

/// Whether a PID exists. Only used where no start time is available.
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_the_state_directory() {
        let dir = tempfile::tempdir().unwrap();
        let mut recorder = Recorder::start(dir.path(), "bound").unwrap();
        recorder.phase("receiving", "long polling");
        recorder.polled();
        recorder.message();
        // Progress is kept in memory and written on the next heartbeat.
        assert!(recorder.state().last_poll_ms > 0);
        assert!(recorder.state().last_message_ms > 0);
        let state = load(dir.path()).unwrap().unwrap();
        assert_eq!(
            state.phase, "receiving",
            "a phase change is written at once"
        );
        assert!(
            state.is_live(now_ms()),
            "the record belongs to this process"
        );
        assert!(state.owns_process());

        recorder.finish();
        // `finish` is a clean stop, so the record is not live any more.
        let state = load(dir.path()).unwrap().unwrap();
        assert_eq!(state.phase, "stopped");
        assert!(!state.is_live(now_ms()));
    }

    #[test]
    fn a_stale_record_is_not_live() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).unwrap().is_none());
        std::fs::write(path(dir.path()), b"not json").unwrap();
        assert!(load(dir.path()).unwrap().is_none());

        let (boot, start) = self_identity();
        let now = now_ms();
        let stale = RuntimeState {
            pid: std::process::id(),
            started_ms: now - STALE_MS - 5_000,
            updated_ms: now - STALE_MS - 1_000,
            phase: "receiving".into(),
            detail: "polling".into(),
            last_poll_ms: now - STALE_MS - 1_000,
            last_message_ms: 0,
            channel: "bound".into(),
            boot_id: boot,
            proc_start: start,
        };
        save(dir.path(), &stale).unwrap();
        let loaded = load(dir.path()).unwrap().unwrap();
        assert!(!loaded.is_live(now), "an old heartbeat is history");
        assert!(loaded.owns_process(), "but the process may still be ours");
    }

    #[test]
    fn a_record_from_another_boot_is_not_live() {
        let dir = tempfile::tempdir().unwrap();
        let mut recorder = Recorder::start(dir.path(), "bound").unwrap();
        recorder.phase("receiving", "polling");
        recorder.finish();
        let mut state = load(dir.path()).unwrap().unwrap();
        // Pretend the file survived a reboot.
        state.boot_id = "00000000-0000-0000-0000-000000000000".to_owned();
        state.phase = "receiving".to_owned();
        state.updated_ms = now_ms();
        state.last_poll_ms = now_ms();
        if self_identity().0.is_empty() {
            // No /proc on this platform: identity cannot be checked at all.
            return;
        }
        assert!(!state.owns_process());
        assert!(!state.is_live(now_ms()));
    }

    #[test]
    fn a_reused_pid_is_not_the_same_process() {
        let (boot, start) = self_identity();
        let mut state = RuntimeState {
            pid: std::process::id(),
            phase: "receiving".into(),
            updated_ms: now_ms(),
            last_poll_ms: now_ms(),
            boot_id: boot,
            // A start time that cannot belong to this process.
            proc_start: start.saturating_add(1).max(1),
            ..RuntimeState::default()
        };
        if start == 0 {
            // No /proc on this platform: nothing to compare, see `owns_process`.
            return;
        }
        assert!(
            !state.owns_process(),
            "a different start time is a different process"
        );
        assert!(!state.is_live(now_ms()));

        state.proc_start = start;
        assert!(state.owns_process());
    }

    #[test]
    fn routine_writes_are_throttled_but_phase_changes_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let mut recorder = Recorder::start(dir.path(), "bound").unwrap();
        recorder.phase("receiving", "polling");
        let first = load(dir.path()).unwrap().unwrap();
        assert_eq!(first.last_poll_ms, 0);
        assert_eq!(first.last_message_ms, 0);
        // Poll and message progress changes memory, not the persisted document.
        for _ in 0..50 {
            recorder.polled();
        }
        recorder.message();
        assert!(recorder.state().last_poll_ms > 0);
        assert!(recorder.state().last_message_ms > 0);
        assert_eq!(load(dir.path()).unwrap().unwrap(), first);

        // A phase change immediately persists both the phase and pending progress.
        recorder.phase("backoff", "network");
        let third = load(dir.path()).unwrap().unwrap();
        assert_eq!(third.phase, "backoff");
        assert_eq!(third.detail, "network");
        assert_eq!(third.last_poll_ms, recorder.state().last_poll_ms);
        assert_eq!(third.last_message_ms, recorder.state().last_message_ms);
        assert!(third.last_poll_ms > 0);
        assert!(third.last_message_ms > 0);

        // Once the heartbeat is due, routine progress is persisted too.
        let mut before_heartbeat = third;
        before_heartbeat.last_poll_ms = 0;
        save(dir.path(), &before_heartbeat).unwrap();
        recorder.last_write = Some(Instant::now() - HEARTBEAT);
        recorder.polled();
        let heartbeat = load(dir.path()).unwrap().unwrap();
        assert_eq!(heartbeat.last_poll_ms, recorder.state().last_poll_ms);
        assert!(heartbeat.last_poll_ms > 0);
        assert!(!recorder.dirty);
        recorder.finish();
    }
}
