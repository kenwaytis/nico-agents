//! Daily Session Rotation lifecycle state machine.
//!
//! Replaces fixed-interval Dreaming with a calendar-driven daily lifecycle
//! (default `04:00` in the configured timezone or `"local"`):
//!
//! 1. Reach daily rotation time for logical day `D`.
//! 2. Wait for any active foreground user task to reach a safe boundary (never abort it!).
//! 3. Seal previous day's active session(s) and bind new session(s) for `D`.
//! 4. Run continuous Dreaming over all unprocessed experience (if `dream.enabled`).
//! 5. Persist Dreaming memory/skill updates and advance Dreaming checkpoints.
//! 6. Archive sealed previous-day session(s) under `<sessions>/archive/<prev_day>/`.
//! 7. Carry forward any unfinished task references into the new session metadata.
//! 8. Mark logical day `D` completed (idempotent across restarts, missed days, and DST).

use crate::{
    agent::Settings,
    config::DreamConfig,
    dream::{self, Trigger},
    runtime::Activity,
    session,
    task::{self, TaskPhase},
    tz::{Clock, SystemClock},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub const STATE_FILE: &str = "daily-state.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RotationPhase {
    #[default]
    Idle,
    Pending,
    ClosingSession,
    Dreaming,
    Archiving,
}

impl RotationPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Pending => "pending",
            Self::ClosingSession => "closing_session",
            Self::Dreaming => "dreaming",
            Self::Archiving => "archiving",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "pending" => Self::Pending,
            "closing_session" => Self::ClosingSession,
            "dreaming" => Self::Dreaming,
            "archiving" => Self::Archiving,
            _ => Self::Idle,
        }
    }

    pub fn is_pending(self) -> bool {
        self != Self::Idle
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealedSession {
    pub base_key: String,
    pub session_id: String,
    pub logical_day: String,
}

impl SealedSession {
    fn to_json(&self) -> Value {
        json!({
            "base_key": self.base_key,
            "session_id": self.session_id,
            "logical_day": self.logical_day,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            base_key: v["base_key"].as_str()?.to_owned(),
            session_id: v["session_id"].as_str()?.to_owned(),
            logical_day: v["logical_day"].as_str()?.to_owned(),
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct DailyState {
    pub active_logical_day: Option<String>,
    pub last_completed_day: Option<String>,
    pub rotation_phase: RotationPhase,
    pub pending_day: Option<String>,
    pub pending_since_ms: u64,
    /// Maps a channel base key (e.g. `"wechat-<hash>"`, `"terminal"`) to its active session id.
    pub active_sessions: BTreeMap<String, String>,
    /// Sessions closed in step 3 and waiting to be archived once Dreaming completes.
    pub closing_sessions: Vec<SealedSession>,
    pub last_timezone: String,
    pub last_schedule: String,
    pub updated_ms: u64,
}

impl DailyState {
    pub fn is_rotation_pending(&self) -> bool {
        self.rotation_phase.is_pending()
    }

    /// Returns the primary active session id for observability (`nico status` / `nico compact`).
    pub fn primary_active_session(&self) -> Option<&str> {
        self.active_sessions
            .iter()
            .find(|(k, _)| k.starts_with("wechat-"))
            .or_else(|| self.active_sessions.iter().next())
            .map(|(_, v)| v.as_str())
    }
}

pub fn state_path(home: &Path) -> PathBuf {
    home.join(STATE_FILE)
}

pub fn load(home: &Path) -> Result<DailyState> {
    let bytes = match fs::read(state_path(home)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DailyState::default()),
        Err(e) => return Err(e.into()),
    };
    let val: Value = serde_json::from_slice(&bytes).context("invalid daily-state.json")?;
    let mut active_sessions = BTreeMap::new();
    if let Some(obj) = val["active_sessions"].as_object() {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                active_sessions.insert(k.clone(), s.to_owned());
            }
        }
    }
    let closing_sessions = val["closing_sessions"]
        .as_array()
        .map(|arr| arr.iter().filter_map(SealedSession::from_json).collect())
        .unwrap_or_default();
    Ok(DailyState {
        active_logical_day: val["active_logical_day"].as_str().map(str::to_owned),
        last_completed_day: val["last_completed_day"].as_str().map(str::to_owned),
        rotation_phase: RotationPhase::parse(val["rotation_phase"].as_str().unwrap_or("idle")),
        pending_day: val["pending_day"].as_str().map(str::to_owned),
        pending_since_ms: val["pending_since_ms"].as_u64().unwrap_or(0),
        active_sessions,
        closing_sessions,
        last_timezone: val["last_timezone"].as_str().unwrap_or("").to_owned(),
        last_schedule: val["last_schedule"].as_str().unwrap_or("").to_owned(),
        updated_ms: val["updated_ms"].as_u64().unwrap_or(0),
    })
}

pub fn save(home: &Path, state: &DailyState) -> Result<()> {
    let value = json!({
        "version": 1,
        "active_logical_day": state.active_logical_day,
        "last_completed_day": state.last_completed_day,
        "rotation_phase": state.rotation_phase.as_str(),
        "pending_day": state.pending_day,
        "pending_since_ms": state.pending_since_ms,
        "active_sessions": state.active_sessions,
        "closing_sessions": state.closing_sessions.iter().map(SealedSession::to_json).collect::<Vec<_>>(),
        "last_timezone": state.last_timezone,
        "last_schedule": state.last_schedule,
        "updated_ms": state.updated_ms,
    });
    fs::create_dir_all(home)?;
    crate::auth::write_private(home, STATE_FILE, &serde_json::to_vec_pretty(&value)?)
}

/// Formats a dated session id strictly within the 64-char session-name limit.
pub fn dated_session_id(base_key: &str, logical_day: &str) -> String {
    let suffix = format!("-{logical_day}");
    let max_base = 64usize.saturating_sub(suffix.len());
    let prefix = if base_key.len() > max_base {
        &base_key[..max_base]
    } else {
        base_key
    };
    format!("{prefix}{suffix}")
}

/// Resolves (or initializes) the active session id for `base_key` (e.g. WeChat owner
/// or default terminal chat). Preserves existing pre-v0.6.0 `<base_key>.jsonl` files
/// on first upgrade until the next daily rotation archives them cleanly.
pub fn resolve_active_session(settings: &Settings, base_key: &str) -> Result<String> {
    resolve_active_session_at(settings, base_key, SystemClock.now_ms())
}

pub fn resolve_active_session_at(
    settings: &Settings,
    base_key: &str,
    now_ms: u64,
) -> Result<String> {
    let mut state = load(&settings.home)?;
    if let Some(existing) = state.active_sessions.get(base_key) {
        return Ok(existing.clone());
    }
    let tz = settings.dream.resolved_timezone()?;
    let sched = settings.dream.parsed_schedule()?;
    let day = tz.logical_day(now_ms, sched).format();

    let chosen = if settings
        .sessions
        .join(format!("{base_key}.jsonl"))
        .is_file()
    {
        // Seamless v0.5.0 upgrade: adopt the existing session file for today.
        base_key.to_owned()
    } else {
        dated_session_id(base_key, &day)
    };

    if state.active_logical_day.is_none() {
        state.active_logical_day = Some(day.clone());
    }
    if state.last_completed_day.is_none() {
        state.last_completed_day = Some(day);
    }
    state.last_timezone = settings.dream.timezone.clone();
    state.last_schedule = settings.dream.schedule.clone();
    state
        .active_sessions
        .insert(base_key.to_owned(), chosen.clone());
    state.updated_ms = now_ms;
    save(&settings.home, &state)?;
    Ok(chosen)
}

/// Computes the next scheduled daily rotation UTC timestamp (ms) after `now_ms`.
pub fn next_rotation_ms(dream: &DreamConfig, state: &DailyState, now_ms: u64) -> Result<u64> {
    let tz = dream.resolved_timezone()?;
    let sched = dream.parsed_schedule()?;
    if state.is_rotation_pending() {
        return Ok(now_ms);
    }
    let current_day = tz.logical_day(now_ms, sched).format();
    if let Some(last) = &state.last_completed_day
        && current_day.as_str() > last.as_str()
    {
        return Ok(now_ms);
    }
    Ok(tz.next_rotation_utc_ms(now_ms, sched))
}

/// Determines whether a daily rotation is due at `now_ms`.
/// Returns `Some(target_logical_day)` when rotation must run (or resume),
/// or `None` when already up to date.
pub fn due_logical_day(
    dream: &DreamConfig,
    state: &mut DailyState,
    now_ms: u64,
) -> Result<Option<String>> {
    let tz = dream.resolved_timezone()?;
    let sched = dream.parsed_schedule()?;
    let current_day = tz.logical_day(now_ms, sched).format();

    if state.rotation_phase.is_pending() {
        let target = match &state.pending_day {
            Some(prev) if prev.as_str() >= current_day.as_str() => prev.clone(),
            _ => current_day,
        };
        return Ok(Some(target));
    }

    match &state.last_completed_day {
        None => {
            // First time daily lifecycle runs on this installation: establish today
            // as baseline so rotation fires cleanly at the next daily boundary.
            state.active_logical_day = Some(current_day.clone());
            state.last_completed_day = Some(current_day);
            state.last_timezone = dream.timezone.clone();
            state.last_schedule = dream.schedule.clone();
            state.updated_ms = now_ms;
            Ok(None)
        }
        Some(last) => {
            // String comparison on ISO YYYY-MM-DD is exact chronological order.
            // Backward clock jumps (`current_day < last`) never re-trigger completed days.
            if current_day.as_str() > last.as_str() {
                Ok(Some(current_day))
            } else {
                Ok(None)
            }
        }
    }
}

/// Outcome of one daily lifecycle tick.
#[derive(Debug, PartialEq, Eq)]
pub enum TickOutcome {
    /// Already up to date for the current logical day.
    UpToDate,
    /// Rotation time arrived while a user task is running; marked pending without interrupting.
    DeferredBusy { pending_day: String },
    /// Rotation is pending; waiting for the configured idle window.
    WaitingIdle { pending_day: String },
    /// Another Dreaming/rotation process already holds the run lock.
    Locked,
    /// Dreaming was interrupted by an incoming user message; rotation remains pending.
    YieldedToUser { pending_day: String },
    /// Dreaming failed; rotation remains pending for retry.
    DreamFailed { pending_day: String, reason: String },
    /// Daily rotation (and Dreaming when enabled) completed cleanly for `day`.
    Rotated {
        day: String,
        archived_sessions: usize,
        dream_status: Option<dream::Status>,
    },
}

/// Executes one idempotent step of the daily rotation + Dreaming lifecycle.
pub async fn tick_daily_lifecycle(
    settings: &Settings,
    activity: &Activity,
    clock: &dyn Clock,
) -> Result<TickOutcome> {
    let now = clock.now_ms();
    let mut state = load(&settings.home)?;
    let had_baseline = state.last_completed_day.is_some();
    let target_day = match due_logical_day(&settings.dream, &mut state, now)? {
        Some(day) => day,
        None => {
            if !had_baseline && state.last_completed_day.is_some() {
                save(&settings.home, &state)?;
            }
            return Ok(TickOutcome::UpToDate);
        }
    };

    // Never interrupt an active foreground user task; mark rotation pending instead.
    if activity.is_busy() {
        mark_pending(&mut state, &target_day, now, settings);
        save(&settings.home, &state)?;
        return Ok(TickOutcome::DeferredBusy {
            pending_day: target_day,
        });
    }

    // Respect idle window before starting rotation/Dreaming.
    let idle_ms = settings.dream.idle_secs.saturating_mul(1000);
    if idle_ms > 0 && now.saturating_sub(activity.last_activity_ms()) < idle_ms {
        mark_pending(&mut state, &target_day, now, settings);
        save(&settings.home, &state)?;
        return Ok(TickOutcome::WaitingIdle {
            pending_day: target_day,
        });
    }

    let Some(run_lock) = dream::acquire_run_lock(&settings.home)? else {
        return Ok(TickOutcome::Locked);
    };

    // Re-load state under the lock in case another process updated it.
    let mut state = load(&settings.home)?;
    let Some(target_day) = due_logical_day(&settings.dream, &mut state, now)? else {
        return Ok(TickOutcome::UpToDate);
    };

    // Step 3: Seal previous day's active sessions and switch active pointers to `target_day`.
    if matches!(
        state.rotation_phase,
        RotationPhase::Idle | RotationPhase::Pending | RotationPhase::ClosingSession
    ) {
        state.rotation_phase = RotationPhase::ClosingSession;
        state.pending_day = Some(target_day.clone());
        if state.pending_since_ms == 0 {
            state.pending_since_ms = now;
        }
        let prev_day = state
            .active_logical_day
            .clone()
            .unwrap_or_else(|| target_day.clone());

        // Also discover any untracked active `.jsonl` files in `settings.sessions`
        // (except ones already dated for `target_day`) so upgraded sessions rotate too.
        let mut to_seal: Vec<SealedSession> = state.closing_sessions.clone();
        let existing_ids: std::collections::BTreeSet<String> =
            to_seal.iter().map(|s| s.session_id.clone()).collect();

        let mut next_active = BTreeMap::new();
        for (base_key, old_sid) in &state.active_sessions {
            let new_sid = dated_session_id(base_key, &target_day);
            if old_sid != &new_sid && !existing_ids.contains(old_sid) {
                to_seal.push(SealedSession {
                    base_key: base_key.clone(),
                    session_id: old_sid.clone(),
                    logical_day: prev_day.clone(),
                });
            }
            next_active.insert(base_key.clone(), new_sid);
        }
        state.active_sessions = next_active;
        state.closing_sessions = to_seal;
        state.rotation_phase = if settings.dream.enabled {
            RotationPhase::Dreaming
        } else {
            RotationPhase::Archiving
        };
        state.last_timezone = settings.dream.timezone.clone();
        state.last_schedule = settings.dream.schedule.clone();
        state.updated_ms = now;
        save(&settings.home, &state)?;
    }

    // Steps 4–6: Dreaming over all unprocessed experience (skipped cleanly if disabled,
    // without advancing the Dreaming checkpoint).
    let mut dream_status = None;
    if state.rotation_phase == RotationPhase::Dreaming {
        if settings.dream.enabled {
            let report =
                dream::run_with_lock(settings, activity, Trigger::Scheduled, false, &run_lock)
                    .await?;
            dream_status = Some(report.status);
            match report.status {
                dream::Status::Completed | dream::Status::Skipped => {
                    state.rotation_phase = RotationPhase::Archiving;
                    state.updated_ms = clock.now_ms();
                    save(&settings.home, &state)?;
                }
                dream::Status::Cancelled => {
                    // Preserve completed page checkpoints; keep rotation pending to resume later.
                    state.rotation_phase = RotationPhase::Pending;
                    state.updated_ms = clock.now_ms();
                    save(&settings.home, &state)?;
                    return Ok(TickOutcome::YieldedToUser {
                        pending_day: target_day,
                    });
                }
                dream::Status::Failed => {
                    state.rotation_phase = RotationPhase::Pending;
                    state.updated_ms = clock.now_ms();
                    save(&settings.home, &state)?;
                    return Ok(TickOutcome::DreamFailed {
                        pending_day: target_day,
                        reason: report.reason,
                    });
                }
            }
        } else {
            // Dreaming disabled: never mark unprocessed experience as consolidated.
            state.rotation_phase = RotationPhase::Archiving;
            state.updated_ms = clock.now_ms();
            save(&settings.home, &state)?;
        }
    }

    // Steps 7–9: Archive sealed previous-day sessions and seed new-day session metadata.
    let mut archived_count = 0usize;
    if state.rotation_phase == RotationPhase::Archiving {
        let mut checkpoint = dream::load(&settings.home)?;
        let mut checkpoint_changed = false;
        let mut handoff_notes: BTreeMap<String, Vec<Value>> = BTreeMap::new();

        for sealed in &state.closing_sessions {
            // Check for any unfinished/blocked task from the sealed session to carry forward.
            if let Ok(Some(old_task)) = task::load(&settings.home, &sealed.session_id)
                && matches!(
                    old_task.phase,
                    TaskPhase::Blocked
                        | TaskPhase::CallingModel
                        | TaskPhase::ExecutingTool
                        | TaskPhase::Compacting
                )
            {
                handoff_notes
                    .entry(sealed.base_key.clone())
                    .or_default()
                    .push(json!({
                        "previous_session": sealed.session_id,
                        "task_id": old_task.task_id,
                        "phase": old_task.phase.as_str(),
                        "prompt_preview": old_task.user_prompt_preview,
                        "blocked_reason": old_task.blocked_reason,
                    }));
            }

            if archive_session_files(&settings.sessions, &sealed.session_id, &sealed.logical_day)? {
                archived_count += 1;
            }

            // Remap existing Dreaming checkpoint position key so already-consolidated
            // archived history is never re-processed (and un-consolidated history stays
            // at offset 0 when Dreaming was disabled).
            let old_key = format!("{}.jsonl", sealed.session_id);
            let new_key = format!("archive/{}/{}.jsonl", sealed.logical_day, sealed.session_id);
            if let Some(pos) = checkpoint.positions.remove(&old_key) {
                checkpoint.positions.insert(new_key, pos);
                checkpoint_changed = true;
            }
        }

        if checkpoint_changed {
            dream::save(&settings.home, &checkpoint)?;
        }

        // Write lightweight `session_meta` header to newly created daily sessions when
        // carrying unfinished task continuity or recording rotation provenance.
        for (base_key, new_sid) in &state.active_sessions {
            let new_path = settings.sessions.join(format!("{new_sid}.jsonl"));
            if !new_path.exists()
                && let Ok(store) = session::Session::open(&settings.sessions, new_sid)
            {
                let mut meta = json!({
                    "type": "session_meta",
                    "logical_day": target_day,
                    "base_key": base_key,
                    "created_ms": clock.now_ms(),
                });
                if let Some(unfinished) = handoff_notes.get(base_key) {
                    meta["unfinished_tasks"] = json!(unfinished);
                }
                let _ = store.append_meta(&meta);
            }
        }

        // Step 10: Mark rotation complete and idempotent for `target_day`.
        state.closing_sessions.clear();
        state.active_logical_day = Some(target_day.clone());
        state.last_completed_day = Some(target_day.clone());
        state.rotation_phase = RotationPhase::Idle;
        state.pending_day = None;
        state.pending_since_ms = 0;
        state.last_timezone = settings.dream.timezone.clone();
        state.last_schedule = settings.dream.schedule.clone();
        state.updated_ms = clock.now_ms();
        save(&settings.home, &state)?;
    }

    drop(run_lock);
    Ok(TickOutcome::Rotated {
        day: target_day,
        archived_sessions: archived_count,
        dream_status,
    })
}

fn mark_pending(state: &mut DailyState, target_day: &str, now: u64, settings: &Settings) {
    if state.rotation_phase == RotationPhase::Idle {
        state.rotation_phase = RotationPhase::Pending;
        state.pending_since_ms = now;
    }
    state.pending_day = Some(target_day.to_owned());
    state.last_timezone = settings.dream.timezone.clone();
    state.last_schedule = settings.dream.schedule.clone();
    state.updated_ms = now;
}

/// Atomically moves `<sessions>/<sid>.jsonl` (plus `.tools.jsonl` and `.index.json`)
/// into `<sessions>/archive/<logical_day>/`. Idempotent if already moved.
fn archive_session_files(
    sessions_root: &Path,
    session_id: &str,
    logical_day: &str,
) -> Result<bool> {
    let src_main = sessions_root.join(format!("{session_id}.jsonl"));
    if !src_main.exists() {
        return Ok(false);
    }
    let archive_dir = sessions_root.join("archive").join(logical_day);
    fs::create_dir_all(&archive_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&archive_dir, fs::Permissions::from_mode(0o700));
    }

    for suffix in [".jsonl", ".tools.jsonl", ".index.json"] {
        let src = sessions_root.join(format!("{session_id}{suffix}"));
        if src.exists() {
            let mut dst = archive_dir.join(format!("{session_id}{suffix}"));
            if dst.exists() {
                // Avoid clobbering if an identically named file already exists in archive.
                dst =
                    archive_dir.join(format!("{session_id}-{}{suffix}", crate::runtime::now_ms()));
            }
            fs::rename(&src, &dst)?;
        }
    }
    let _ = fs::remove_file(sessions_root.join(format!("{session_id}.lock")));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dated_session_id_respects_64_char_limit() {
        let long_wechat = format!("wechat-{}", "a".repeat(60));
        let dated = dated_session_id(&long_wechat, "2026-12-10");
        assert!(dated.len() <= 64);
        assert!(dated.ends_with("-2026-12-10"));
        assert!(session::validate_name(&dated).is_ok());
    }

    #[test]
    fn due_logical_day_is_idempotent_and_handles_missed_days_and_backward_clock() {
        let dream = DreamConfig {
            schedule: "04:00".into(),
            timezone: "UTC".into(),
            ..DreamConfig::default()
        };
        let mut state = DailyState::default();
        // 2026-12-10 05:00 UTC -> baseline set to 2026-12-10, not due yet.
        let t1 = crate::tz::TimeZone::utc().local_to_utc_ms(
            crate::tz::CivilDate::new(2026, 12, 10).unwrap(),
            crate::tz::DailyTime::parse("05:00").unwrap(),
        );
        assert_eq!(due_logical_day(&dream, &mut state, t1).unwrap(), None);
        assert_eq!(state.last_completed_day.as_deref(), Some("2026-12-10"));

        // Same day 23:00 UTC -> not due.
        assert_eq!(
            due_logical_day(&dream, &mut state, t1 + 18 * 3600 * 1000).unwrap(),
            None
        );

        // Backward clock jump to 2026-12-09 -> never re-triggers!
        assert_eq!(
            due_logical_day(&dream, &mut state, t1 - 24 * 3600 * 1000).unwrap(),
            None
        );

        // 5 days later (VPS was offline) -> single consolidated target day 2026-12-15!
        let t_five_days = t1 + 5 * 86_400 * 1000;
        assert_eq!(
            due_logical_day(&dream, &mut state, t_five_days)
                .unwrap()
                .as_deref(),
            Some("2026-12-15")
        );
    }
}
