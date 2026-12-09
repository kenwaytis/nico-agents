use crate::i18n::t;
use anyhow::{Context, Result, bail};
use fs2::FileExt;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    fs::OpenOptions,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Mutex, watch};

/// Content digest used to detect documents that changed after they were read.
pub fn digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Formats Unix milliseconds as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn format_utc(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's days-to-civil conversion, valid for the Unix epoch onwards.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Shared signal for "the user is active" and "cancel background work".
///
/// Dreaming waits for changes and aborts as soon as the user sends something,
/// so interaction never has to wait for a full background model call.
#[derive(Clone)]
pub struct Activity {
    inner: Arc<Inner>,
}

struct Inner {
    epoch: watch::Sender<u64>,
    busy: AtomicUsize,
    last_ms: AtomicU64,
}

pub struct BusyGuard(Activity);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.inner.busy.fetch_sub(1, Ordering::SeqCst);
        self.0.inner.last_ms.store(now_ms(), Ordering::Relaxed);
    }
}

impl Activity {
    pub fn new() -> Self {
        let (epoch, _receiver) = watch::channel(0u64);
        Self {
            inner: Arc::new(Inner {
                epoch,
                busy: AtomicUsize::new(0),
                last_ms: AtomicU64::new(now_ms()),
            }),
        }
    }
    /// Current change marker, captured before a cancellable operation starts.
    pub fn mark(&self) -> u64 {
        *self.inner.epoch.borrow()
    }
    /// Signals user activity; cancels waiting background work.
    pub fn poke(&self) {
        self.inner.last_ms.store(now_ms(), Ordering::Relaxed);
        self.inner.epoch.send_modify(|value| *value += 1);
    }
    /// Marks the caller as doing foreground work for as long as the guard lives.
    pub fn enter(&self) -> BusyGuard {
        self.inner.busy.fetch_add(1, Ordering::SeqCst);
        self.inner.last_ms.store(now_ms(), Ordering::Relaxed);
        BusyGuard(self.clone())
    }
    pub fn is_busy(&self) -> bool {
        self.inner.busy.load(Ordering::SeqCst) > 0
    }
    pub fn last_activity_ms(&self) -> u64 {
        self.inner.last_ms.load(Ordering::Relaxed)
    }
    /// Resolves as soon as the marker changes; returns immediately if it already did.
    pub async fn wait_change(&self, mark: u64) {
        let mut receiver = self.inner.epoch.subscribe();
        if *receiver.borrow_and_update() != mark {
            return;
        }
        let _ = receiver.changed().await;
    }
}

impl Default for Activity {
    fn default() -> Self {
        Self::new()
    }
}

static PROCESS_LOCK: Mutex<()> = Mutex::const_new(());

/// Serializes workspace writes between Awake turns and Dreaming runs.
///
/// Inside one process an async mutex is enough; the file lock additionally keeps
/// a foreground `chat` or a second `serve` out while another process writes.
pub struct WriteLock {
    _process: tokio::sync::MutexGuard<'static, ()>,
    _file: std::fs::File,
}

/// Typed cancellation error so callers never rely on localized error text.
#[derive(Debug)]
pub struct RunCancelled;

impl std::fmt::Display for RunCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&t("agent.err.run_cancelled"))
    }
}

impl std::error::Error for RunCancelled {}

pub fn is_cancelled(error: &anyhow::Error) -> bool {
    error.downcast_ref::<RunCancelled>().is_some() || error.to_string().contains("run cancelled")
}

/// Waits up to 60 s for the workspace write lock.
pub async fn lock_workspace(home: &Path) -> Result<WriteLock> {
    let process = PROCESS_LOCK.lock().await;
    std::fs::create_dir_all(home)?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options
        .open(home.join("workspace.lock"))
        .with_context(|| t("runtime.err.lock_open"))?;
    for _ in 0..600 {
        if file.try_lock_exclusive().is_ok() {
            return Ok(WriteLock {
                _process: process,
                _file: file,
            });
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!("{}", t("runtime.err.lock_busy"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_formatting_is_correct() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(1_767_225_600_000), "2026-01-01T00:00:00Z");
        assert_eq!(format_utc(1_735_689_599_000), "2024-12-31T23:59:59Z");
    }

    #[tokio::test]
    async fn activity_cancels_on_poke() {
        let activity = Activity::new();
        let mark = activity.mark();
        let waiter = {
            let activity = activity.clone();
            tokio::spawn(async move { activity.wait_change(mark).await })
        };
        activity.poke();
        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .unwrap()
            .unwrap();
        // A stale marker resolves immediately.
        activity.wait_change(mark).await;
    }

    #[tokio::test]
    async fn busy_guard_tracks_foreground_work() {
        let activity = Activity::new();
        assert!(!activity.is_busy());
        let guard = activity.enter();
        assert!(activity.is_busy());
        drop(guard);
        assert!(!activity.is_busy());
    }
}
