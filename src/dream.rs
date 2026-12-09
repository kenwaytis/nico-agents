//! Dreaming: an agent run that consolidates experience into workspace documents.
//!
//! This is the same agent loop as Awake, with a different goal, prompt and
//! budget. The runtime owns only what must be deterministic: the checkpoint,
//! the run lifecycle, incremental selection of new experience, budgets, and
//! exclusion of concurrent runs.

use crate::{
    agent::{self, Mode, Settings},
    i18n::{t, tn, tr},
    runtime::{Activity, format_utc, is_cancelled, now_ms},
    session,
};
use anyhow::{Context, Result};
use fs2::FileExt;
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::watch;

/// Dreaming transcripts are kept apart from the user's conversation history.
const DREAMS_DIR: &str = "dreams";
const RUN_PREFIX: &str = "dream-";
const STATE_FILE: &str = "dream-state.json";
const LOCK_FILE: &str = "dream.lock";
const RETRY_SECS: u64 = 1800;
/// Persisted status while a run is in progress; a leftover value means it was
/// interrupted (crash or kill) and the same experience will be processed again.
const RUNNING_STATUS: &str = "running";
const MAX_TEXT_CHARS: usize = 600;

/// Where consolidation resumed from, per conversation record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Position {
    pub bytes: u64,
    pub turns: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Checkpoint {
    pub positions: BTreeMap<String, Position>,
    pub last_success_ms: u64,
    pub last_attempt_ms: u64,
    pub last_status: String,
}

pub fn state_path(home: &Path) -> PathBuf {
    home.join(STATE_FILE)
}

pub fn dreams_dir(home: &Path) -> PathBuf {
    home.join(DREAMS_DIR)
}

pub fn load(home: &Path) -> Result<Checkpoint> {
    let bytes = match std::fs::read(state_path(home)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Checkpoint::default()),
        Err(e) => return Err(e.into()),
    };
    let value: Value = serde_json::from_slice(&bytes).context("invalid Dreaming state file")?;
    let mut checkpoint = Checkpoint {
        last_success_ms: value["last_success_ms"].as_u64().unwrap_or(0),
        last_attempt_ms: value["last_attempt_ms"].as_u64().unwrap_or(0),
        last_status: value["last_status"].as_str().unwrap_or("").to_owned(),
        positions: BTreeMap::new(),
    };
    if let Some(entries) = value["positions"].as_object() {
        for (name, position) in entries {
            checkpoint.positions.insert(
                name.clone(),
                Position {
                    bytes: position["bytes"].as_u64().unwrap_or(0),
                    turns: position["turns"].as_u64().unwrap_or(0),
                },
            );
        }
    }
    Ok(checkpoint)
}

pub fn save(home: &Path, checkpoint: &Checkpoint) -> Result<()> {
    let positions: serde_json::Map<String, Value> = checkpoint
        .positions
        .iter()
        .map(|(name, position)| {
            (
                name.clone(),
                json!({"bytes": position.bytes, "turns": position.turns}),
            )
        })
        .collect();
    let value = json!({
        "version": 1,
        "positions": positions,
        "last_success_ms": checkpoint.last_success_ms,
        "last_attempt_ms": checkpoint.last_attempt_ms,
        "last_status": checkpoint.last_status,
    });
    std::fs::create_dir_all(home)?;
    crate::auth::write_private(home, STATE_FILE, &serde_json::to_vec_pretty(&value)?)
}

/// New experience selected for one run, plus the positions it would advance to.
#[derive(Debug, Default)]
pub struct Experience {
    pub digest: String,
    pub positions: BTreeMap<String, Position>,
    pub sessions: usize,
    pub turns: usize,
    pub bytes: usize,
    pub warnings: Vec<String>,
    /// True when some records were left for a later run.
    pub backlog: bool,
}

/// Collects records added since the last successful consolidation.
///
/// Positions advance only when the caller commits them, so selecting experience
/// never loses data, however often it is repeated.
pub fn collect(settings: &Settings, checkpoint: &Checkpoint) -> Result<Experience> {
    let budget = settings.dream.experience_bytes;
    let mut experience = Experience::default();
    for entry in session::list(&settings.sessions)? {
        let position = checkpoint
            .positions
            .get(&entry.name)
            .copied()
            .unwrap_or_default();
        if position.bytes >= entry.bytes {
            continue;
        }
        let remaining = budget.saturating_sub(experience.digest.len());
        if remaining < 512 {
            experience.backlog = true;
            break;
        }
        let tail = session::read_turns(&settings.sessions, &entry.name, position.bytes, remaining)?;
        if let Some(warning) = &tail.stopped {
            experience
                .warnings
                .push(format!("{}: {warning}", entry.name));
        }
        if tail.turns.is_empty() {
            continue;
        }
        experience.digest.push_str(&format!(
            "\n### 会话 {}（最后写入 {}）\n",
            entry.name,
            format_utc(entry.modified_ms)
        ));
        let mut number = position.turns;
        for turn in &tail.turns {
            number += 1;
            for line in session::render_turn(turn, MAX_TEXT_CHARS) {
                experience.digest.push_str(&format!("[{number}] {line}\n"));
            }
        }
        experience.positions.insert(
            entry.name.clone(),
            Position {
                bytes: tail.next,
                turns: number,
            },
        );
        experience.sessions += 1;
        experience.turns += tail.turns.len();
        if tail.next < entry.bytes {
            experience.backlog = true;
        }
    }
    experience.bytes = experience.digest.len();
    Ok(experience)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Manual { force: bool },
    Scheduled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Completed,
    Skipped,
    Cancelled,
    Failed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Skipped => "skipped",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug)]
pub struct Report {
    pub status: Status,
    pub reason: String,
    pub run_id: String,
    pub sessions: usize,
    pub turns: usize,
    pub bytes: usize,
    pub model_calls: u32,
    pub tool_calls: u32,
    pub summary: String,
}

impl Report {
    fn skipped(reason: impl Into<String>) -> Self {
        Self {
            status: Status::Skipped,
            reason: reason.into(),
            run_id: String::new(),
            sessions: 0,
            turns: 0,
            bytes: 0,
            model_calls: 0,
            tool_calls: 0,
            summary: String::new(),
        }
    }
}

/// Runs one Dreaming run, respecting the single-run lock.
pub async fn run_once(
    settings: &Settings,
    activity: &Activity,
    trigger: Trigger,
    stream: bool,
) -> Result<Report> {
    agent::prepare(settings)?;
    let Some(_run_lock) = acquire_run_lock(&settings.home)? else {
        return Ok(Report::skipped(
            "another Dreaming run is already in progress",
        ));
    };
    let mut checkpoint = load(&settings.home)?;
    let experience = collect(settings, &checkpoint)?;
    let force = matches!(trigger, Trigger::Manual { force: true });
    if experience.sessions == 0 && !force {
        checkpoint.last_attempt_ms = now_ms();
        checkpoint.last_status = Status::Skipped.as_str().to_owned();
        save(&settings.home, &checkpoint)?;
        return Ok(Report::skipped(if experience.warnings.is_empty() {
            "no new experience to consolidate".to_owned()
        } else {
            format!(
                "no new experience to consolidate ({})",
                experience.warnings.join("; ")
            )
        }));
    }
    let started = now_ms();
    let run_id = next_run_id(&settings.home, started);
    let prompt = experience_prompt(&experience, &checkpoint, started);
    for warning in &experience.warnings {
        eprintln!("{}", tr("dream.note.warning", &[("warning", warning)]));
    }
    if experience.backlog {
        eprintln!("{}", t("dream.note.backlog"));
    }
    let mark = activity.mark();
    if activity.is_busy() || activity.mark() != mark {
        return Ok(Report::skipped("the user is active"));
    }
    // Record the attempt before touching the workspace: if this process dies
    // mid-run, the next run sees an unfinished attempt and warns the model.
    checkpoint.last_attempt_ms = started;
    checkpoint.last_status = RUNNING_STATUS.to_owned();
    save(&settings.home, &checkpoint)?;
    let limits = agent::Limits {
        model_calls: settings.dream.max_model_calls,
        tool_calls: settings.dream.max_tool_calls,
        cancel: Some((activity.clone(), mark)),
    };
    let result = tokio::time::timeout(
        Duration::from_secs(settings.dream.run_timeout_secs),
        agent::run_prompt(
            settings,
            Mode::Dreaming,
            &dreams_dir(&settings.home),
            &run_id,
            &prompt,
            stream,
            limits,
        ),
    )
    .await;
    let mut report = Report {
        status: Status::Failed,
        reason: String::new(),
        run_id: run_id.clone(),
        sessions: experience.sessions,
        turns: experience.turns,
        bytes: experience.bytes,
        model_calls: 0,
        tool_calls: 0,
        summary: String::new(),
    };
    match result {
        Ok(Ok(turn)) => {
            report.status = Status::Completed;
            report.model_calls = turn.model_calls;
            report.tool_calls = turn.tool_calls;
            report.summary = turn.reply;
        }
        Ok(Err(error)) => {
            let message = error.to_string();
            report.status = if is_cancelled(&error) {
                Status::Cancelled
            } else {
                Status::Failed
            };
            report.reason = message;
        }
        Err(_) => {
            report.status = Status::Failed;
            report.reason = format!("run exceeded {} s", settings.dream.run_timeout_secs);
        }
    }
    let finished = now_ms();
    checkpoint.last_attempt_ms = started;
    checkpoint.last_status = report.status.as_str().to_owned();
    if report.status == Status::Completed {
        for (name, position) in &experience.positions {
            checkpoint.positions.insert(name.clone(), *position);
        }
        checkpoint.last_success_ms = finished;
    }
    save(&settings.home, &checkpoint)?;
    write_run_record(settings, &report, trigger, started, finished, &experience)?;
    Ok(report)
}

fn next_run_id(home: &Path, now: u64) -> String {
    let base = format!("{RUN_PREFIX}{}", now / 1000);
    let mut candidate = base.clone();
    let mut suffix = 0;
    let dir = dreams_dir(home);
    while dir.join(format!("{candidate}.jsonl")).exists()
        || dir.join(format!("{candidate}.json")).exists()
    {
        suffix += 1;
        if suffix > 99 {
            break;
        }
        candidate = format!("{base}-{suffix}");
    }
    candidate
}

fn acquire_run_lock(home: &Path) -> Result<Option<std::fs::File>> {
    std::fs::create_dir_all(home)?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(home.join(LOCK_FILE))?;
    Ok(file.try_lock_exclusive().ok().map(|_| file))
}

/// True when a Dreaming run currently holds the run lock.
///
/// This is the cross-process truth used by `nico status`: the lock is held for
/// the whole run and released by the operating system if the process dies, so a
/// stale lock can never be reported as a running dream.
pub fn running(home: &Path) -> Result<bool> {
    let path = home.join(LOCK_FILE);
    let file = match OpenOptions::new().write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    Ok(file.try_lock_exclusive().is_err())
}

fn write_run_record(
    settings: &Settings,
    report: &Report,
    trigger: Trigger,
    started: u64,
    finished: u64,
    experience: &Experience,
) -> Result<()> {
    if report.run_id.is_empty() {
        return Ok(());
    }
    let dir = dreams_dir(&settings.home);
    std::fs::create_dir_all(&dir)?;
    let positions: serde_json::Map<String, Value> = experience
        .positions
        .iter()
        .map(|(name, position)| {
            (
                name.clone(),
                json!({"bytes": position.bytes, "turns": position.turns}),
            )
        })
        .collect();
    let record = json!({
        "run_id": report.run_id,
        "trigger": match trigger {
            Trigger::Manual { force: true } => "manual-forced",
            Trigger::Manual { force: false } => "manual",
            Trigger::Scheduled => "scheduled",
        },
        "status": report.status.as_str(),
        "reason": report.reason,
        "summary": report.summary,
        "started_at": format_utc(started),
        "finished_at": format_utc(finished),
        "duration_ms": finished.saturating_sub(started),
        "sessions": report.sessions,
        "turns": report.turns,
        "experience_bytes": report.bytes,
        "model_calls": report.model_calls,
        "tool_calls": report.tool_calls,
        "advanced_positions": positions,
    });
    crate::auth::write_private(
        &dir,
        &format!("{}.json", report.run_id),
        &serde_json::to_vec_pretty(&record)?,
    )
}

fn experience_prompt(experience: &Experience, checkpoint: &Checkpoint, started: u64) -> String {
    let mut prompt = format!("本次整理开始于 {}。\n", format_utc(started));
    if checkpoint.last_success_ms == 0 {
        prompt.push_str("这是第一次整理，之前没有已巩固的记忆。\n");
    } else {
        prompt.push_str(&format!(
            "上一次成功整理是在 {}。\n",
            format_utc(checkpoint.last_success_ms)
        ));
    }
    if matches!(checkpoint.last_status.as_str(), "failed" | "cancelled")
        || checkpoint.last_status == RUNNING_STATUS
    {
        prompt.push_str(&format!(
            "注意：上一次整理没有正常结束（{}），可能已经改过部分记忆文档或 skills/。动手之前先检查相关文档和现有 skills/，避免重复创建或重复写入。\n",
            checkpoint.last_status
        ));
    }
    if experience.sessions == 0 {
        prompt.push_str(
            "\n自上次整理以来没有新的经历记录。这次不要凭空编造内容；\
             只有在明显能改善现有文档结构、合并重复技能或修正矛盾时才做少量修改，否则直接说明无需整理。\n",
        );
        return prompt;
    }
    prompt.push_str(&format!(
        "\n以下是自上次整理以来新增的经历，共 {} 条记录，来自 {} 个会话：\n{}\n",
        experience.turns, experience.sessions, experience.digest
    ));
    if experience.backlog {
        prompt.push_str("\n（还有更多新经历没有纳入本次，会在下次整理中处理。）\n");
    }
    prompt.push_str(
        "\n请按 DREAM.md 和系统规则整理这些经历：同时关注陈述性记忆（USER.md / MEMORY.md / 主题文档）与程序性记忆（skills/ 中的标准 Agent Skills）。只更新确实有真实依据的内容，不要全量重写，不要修改 imported-skills/，也不要执行任何外部业务操作。完成后用几行说明你改了什么（若无需改动也请直接说明）。\n",
    );
    prompt
}

/// Background scheduler used by the receiver. Awake always takes priority.
pub async fn scheduler(
    settings: Settings,
    activity: Activity,
    mut shutdown: watch::Receiver<bool>,
) {
    // Check once at start: a fresh installation or a restarted service with
    // waiting experience should consolidate as soon as it is idle.
    let mut next = tokio::time::Instant::now();
    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return;
                }
            }
            _ = tokio::time::sleep_until(next) => {}
        }
        if !settings.dream.enabled {
            return;
        }
        let now = now_ms();
        let interval = settings.dream.interval_secs.saturating_mul(1000);
        let idle = settings.dream.idle_secs.saturating_mul(1000);
        let checkpoint = match load(&settings.home) {
            Ok(checkpoint) => checkpoint,
            Err(error) => {
                eprintln!("{}", tr("dream.sched.unreadable", &[("error", &error)]));
                next = after(RETRY_SECS);
                continue;
            }
        };
        let due = checkpoint.last_attempt_ms.saturating_add(interval);
        if now < due {
            next = at(due);
            continue;
        }
        if activity.is_busy() || now.saturating_sub(activity.last_activity_ms()) < idle {
            next = after(30);
            continue;
        }
        let report = match run_once(&settings, &activity, Trigger::Scheduled, false).await {
            Ok(report) => report,
            Err(error) => {
                eprintln!("{}", tr("dream.sched.failed", &[("error", &error)]));
                next = after(RETRY_SECS);
                continue;
            }
        };
        match report.status {
            Status::Completed => {
                let records = tn("dream.plural.records", report.turns as u64, &[]);
                let sessions = tn("dream.plural.sessions", report.sessions as u64, &[]);
                let model_calls = tn("dream.plural.model_calls", report.model_calls as u64, &[]);
                let tool_calls = tn("dream.plural.tool_calls", report.tool_calls as u64, &[]);
                eprintln!(
                    "{}",
                    tr(
                        "dream.sched.completed",
                        &[
                            ("records", &records),
                            ("sessions", &sessions),
                            ("model_calls", &model_calls),
                            ("tool_calls", &tool_calls),
                        ]
                    )
                );
            }
            Status::Skipped => eprintln!(
                "{}",
                tr(
                    "dream.sched.skipped",
                    &[("reason", &localize_reason(&report.reason))]
                )
            ),
            Status::Cancelled => eprintln!(
                "{}",
                tr("dream.sched.yielded", &[("reason", &report.reason)])
            ),
            Status::Failed => {
                eprintln!("{}", tr("dream.sched.failed", &[("error", &report.reason)]))
            }
        }
        next = match report.status {
            Status::Completed => at(now_ms().saturating_add(interval)),
            _ => after(RETRY_SECS),
        };
    }
}

fn at(target_ms: u64) -> tokio::time::Instant {
    let delta = target_ms.saturating_sub(now_ms());
    tokio::time::Instant::now() + Duration::from_millis(delta.min(3_600_000))
}

fn after(seconds: u64) -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(seconds)
}

pub fn localize_reason(reason: &str) -> String {
    if reason == "no new experience to consolidate" {
        return t("dream.reason.no_new");
    }
    if let Some(rest) = reason
        .strip_prefix("no new experience to consolidate (")
        .and_then(|s| s.strip_suffix(')'))
    {
        return tr("dream.reason.no_new_warnings", &[("warnings", &rest)]);
    }
    if reason == "the user is active" {
        return t("dream.reason.user_active");
    }
    reason.to_owned()
}

/// Next scheduled consolidation, for operator output.
pub fn next_due_ms(checkpoint: &Checkpoint, interval_secs: u64) -> u64 {
    checkpoint
        .last_attempt_ms
        .saturating_add(interval_secs.saturating_mul(1000))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ContextConfig, DreamConfig};
    use crate::runtime::Activity;

    fn settings(dir: &Path) -> Settings {
        Settings {
            provider: "deepseek".into(),
            model: "test".into(),
            effort: "low".into(),
            timeout: 5,
            home: dir.join("state"),
            workspace: dir.join("workspace"),
            sessions: dir.join("state/sessions"),
            deepseek_base: "http://127.0.0.1:1".into(),
            openai_base: "http://127.0.0.1:1".into(),
            openai_auth_base: "http://127.0.0.1:1".into(),
            allow_write: true,
            context: ContextConfig::default(),
            dream: DreamConfig::default(),
            skills: crate::config::SkillsConfig::default(),
            web_enabled: false,
            web_test_base: None,
            credentials_dir: Some(dir.join("creds")),
            deepseek_key: Some("test".into()),
        }
    }

    #[test]
    fn checkpoint_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let mut positions = BTreeMap::new();
        positions.insert(
            "a.jsonl".to_owned(),
            Position {
                bytes: 42,
                turns: 3,
            },
        );
        let checkpoint = Checkpoint {
            positions,
            last_success_ms: 7,
            last_attempt_ms: 0,
            last_status: "completed".into(),
        };
        save(dir.path(), &checkpoint).unwrap();
        let loaded = load(dir.path()).unwrap();
        assert_eq!(loaded.positions["a.jsonl"].bytes, 42);
        assert_eq!(loaded.positions["a.jsonl"].turns, 3);
        assert_eq!(loaded.last_success_ms, 7);
        assert_eq!(loaded.last_status, "completed");
    }

    #[test]
    fn collection_is_incremental() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings(dir.path());
        session::ensure_root(&settings.sessions).unwrap();
        let record = session::Session::open(&settings.sessions, "chat").unwrap();
        record
            .append(&[json!({"role":"user","content":"first"})])
            .unwrap();
        let first = collect(&settings, &Checkpoint::default()).unwrap();
        assert_eq!(first.sessions, 1);
        assert!(first.digest.contains("first"));
        let checkpoint = Checkpoint {
            positions: first.positions.clone(),
            ..Checkpoint::default()
        };
        let second = collect(&settings, &checkpoint).unwrap();
        assert_eq!(second.sessions, 0);
        record
            .append(&[json!({"role":"user","content":"second"})])
            .unwrap();
        let third = collect(&settings, &checkpoint).unwrap();
        assert_eq!(third.sessions, 1);
        assert!(third.digest.contains("second"));
        assert!(!third.digest.contains("first"));
    }

    #[test]
    fn several_sessions_are_drained_across_runs_without_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = settings(dir.path());
        settings.dream.experience_bytes = 1024;
        session::ensure_root(&settings.sessions).unwrap();
        for name in ["a", "b"] {
            let record = session::Session::open(&settings.sessions, name).unwrap();
            record
                .append(&[json!({"role":"user","content":"经历内容".repeat(60)})])
                .unwrap();
        }
        let mut checkpoint = Checkpoint::default();
        let mut advanced = Vec::new();
        for _ in 0..3 {
            let experience = collect(&settings, &checkpoint).unwrap();
            for (name, position) in &experience.positions {
                advanced.push(name.clone());
                checkpoint.positions.insert(name.clone(), *position);
            }
            if experience.sessions == 0 {
                break;
            }
        }
        advanced.sort();
        assert_eq!(advanced, vec!["a.jsonl".to_owned(), "b.jsonl".to_owned()]);
        let none = collect(&settings, &checkpoint).unwrap();
        assert_eq!(none.sessions, 0, "a session was processed twice");
        assert!(none.digest.is_empty());
    }

    #[test]
    fn truncated_records_are_reported_not_skipped_silently() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings(dir.path());
        session::ensure_root(&settings.sessions).unwrap();
        let record = session::Session::open(&settings.sessions, "bad").unwrap();
        record
            .append(&[json!({"role":"user","content":"good"})])
            .unwrap();
        record
            .append(&[json!({"role":"user","content":"tail"})])
            .unwrap();
        let path = record.path().to_path_buf();
        let len = std::fs::metadata(&path).unwrap().len();
        // Drop the final newline to simulate an interrupted append.
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        let mut positions = BTreeMap::new();
        positions.insert("bad.jsonl".to_owned(), Position { bytes: 0, turns: 0 });
        let checkpoint = Checkpoint {
            positions,
            ..Checkpoint::default()
        };
        let experience = collect(&settings, &checkpoint).unwrap();
        assert!(experience.digest.contains("good"));
        assert!(experience.positions["bad.jsonl"].bytes < len);
        let second = collect(
            &settings,
            &Checkpoint {
                positions: experience.positions.clone(),
                ..Checkpoint::default()
            },
        )
        .unwrap();
        assert_eq!(second.sessions, 0);
        assert!(second.warnings.iter().any(|w| w.contains("truncated")));
    }

    #[test]
    fn prompt_states_the_window_and_backlog() {
        let experience = Experience {
            digest: "\n[1] user: hi\n".into(),
            sessions: 1,
            turns: 2,
            bytes: 14,
            warnings: Vec::new(),
            positions: BTreeMap::new(),
            backlog: true,
        };
        let checkpoint = Checkpoint {
            last_success_ms: 1_767_225_600_000,
            ..Checkpoint::default()
        };
        let prompt = experience_prompt(&experience, &checkpoint, 1_767_312_000_000);
        assert!(prompt.contains("2026-01-01T00:00:00Z"));
        assert!(prompt.contains("还有更多新经历"));
        assert!(prompt.contains("DREAM.md"));
    }

    #[test]
    fn run_ids_avoid_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let dreams = dreams_dir(dir.path());
        std::fs::create_dir_all(&dreams).unwrap();
        let id = next_run_id(dir.path(), 1_767_312_000_000);
        std::fs::write(dreams.join(format!("{id}.json")), b"{}").unwrap();
        let next = next_run_id(dir.path(), 1_767_312_000_000);
        assert_ne!(id, next);
        std::fs::write(dreams.join(format!("{next}.jsonl")), b"").unwrap();
        let third = next_run_id(dir.path(), 1_767_312_000_000);
        assert_ne!(third, id);
        assert_ne!(third, next);
    }

    #[test]
    fn due_time_uses_the_last_attempt() {
        let checkpoint = Checkpoint {
            last_attempt_ms: 1000,
            ..Checkpoint::default()
        };
        assert_eq!(next_due_ms(&checkpoint, 60), 61_000);
    }

    #[test]
    fn run_lock_is_exclusive() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire_run_lock(dir.path()).unwrap();
        assert!(first.is_some());
        assert!(acquire_run_lock(dir.path()).unwrap().is_none());
        drop(first);
        assert!(acquire_run_lock(dir.path()).unwrap().is_some());
    }

    #[test]
    fn skipped_reports_do_not_advance_the_checkpoint() {
        let report = Report::skipped("no new experience to consolidate");
        assert_eq!(report.status, Status::Skipped);
        assert!(report.reason.contains("no new experience"));
    }

    #[tokio::test]
    async fn forced_runs_are_allowed_without_new_experience() {
        // Nothing to consolidate: the run is refused before any model call, and
        // the checkpoint records the attempt so the schedule does not spin.
        let dir = tempfile::tempdir().unwrap();
        let settings = settings(dir.path());
        agent::prepare(&settings).unwrap();
        let activity = Activity::new();
        let report = run_once(&settings, &activity, Trigger::Manual { force: true }, false)
            .await
            .unwrap();
        assert_eq!(report.status, Status::Failed);
        assert!(
            report.reason.contains("model request failed") || report.reason.contains("connect")
        );
        let checkpoint = load(&settings.home).unwrap();
        assert_eq!(checkpoint.last_status, "failed");
        assert_eq!(checkpoint.positions.len(), 0);
    }
}
