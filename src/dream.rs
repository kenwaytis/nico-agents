//! Dreaming: continuous multi-page cognitive consolidation and daily scheduler.
//!
//! Dreaming runs the exact same continuous Agent Loop and shared Context
//! Compaction engine as Awake, with `DREAM.md` loaded and zero artificial
//! model-call, tool-call, wall-clock, or total-experience caps.
//!
//! Experience is read in bounded pages (`experience_page_bytes`) until all
//! unprocessed history across active and archived sessions is drained.
//! Checkpoints advance ONLY after each page is fully consolidated (never on
//! Compaction), so interruptions and crashes resume cleanly without duplicating
//! or losing experience.

use crate::{
    agent::{self, Mode, RunOptions, Settings},
    i18n::{t, tn, tr},
    lifecycle::{self, TickOutcome},
    runtime::{Activity, format_utc, is_cancelled, now_ms},
    session,
    tz::{Clock, SystemClock},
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
    sync::Arc,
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
/// interrupted (crash or kill) and uncommitted pages will be processed again.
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
    pub last_run_id: String,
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
        last_run_id: value["last_run_id"].as_str().unwrap_or("").to_owned(),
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
        "last_run_id": checkpoint.last_run_id,
    });
    std::fs::create_dir_all(home)?;
    crate::auth::write_private(home, STATE_FILE, &serde_json::to_vec_pretty(&value)?)
}

/// One page of unprocessed experience selected for consolidation, plus the
/// positions it would advance to once consolidated.
#[derive(Debug, Default)]
pub struct Experience {
    pub digest: String,
    pub positions: BTreeMap<String, Position>,
    pub sessions: usize,
    pub turns: usize,
    pub bytes: usize,
    pub warnings: Vec<String>,
    /// True when more unprocessed records follow in subsequent pages.
    pub more_pages: bool,
}

/// Collects one page (up to `dream.experience_page_bytes`) of records added
/// since the last committed checkpoint across both archived and active sessions.
///
/// Positions advance only when the caller commits them after a page finishes,
/// so selecting experience or compacting context never loses data.
pub fn collect(settings: &Settings, checkpoint: &Checkpoint) -> Result<Experience> {
    let page_budget = settings.dream.experience_page_bytes;
    let mut experience = Experience::default();
    for entry in session::list_all_for_dreaming(&settings.sessions)? {
        let position = checkpoint
            .positions
            .get(&entry.name)
            .copied()
            .unwrap_or_default();
        if position.bytes >= entry.bytes {
            continue;
        }
        let remaining = page_budget.saturating_sub(experience.digest.len());
        if remaining < 512 && experience.sessions > 0 {
            experience.more_pages = true;
            break;
        }
        let tail = session::read_turns(
            &settings.sessions,
            &entry.name,
            position.bytes,
            remaining.max(512),
        )?;
        if let Some(warning) = &tail.stopped {
            experience
                .warnings
                .push(format!("{}: {warning}", entry.name));
        }
        if tail.turns.is_empty() {
            // If only metadata/compaction lines existed up to `tail.next` and no error stopped it,
            // advance past those non-experience bytes cleanly.
            if tail.stopped.is_none() && tail.next > position.bytes {
                experience.positions.insert(
                    entry.name.clone(),
                    Position {
                        bytes: tail.next,
                        turns: position.turns,
                    },
                );
            }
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
        if tail.next < entry.bytes && tail.stopped.is_none() {
            experience.more_pages = true;
            break;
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
    pub pages: usize,
    pub model_calls: u64,
    pub tool_calls: u64,
    pub compactions: u64,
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
            pages: 0,
            model_calls: 0,
            tool_calls: 0,
            compactions: 0,
            summary: String::new(),
        }
    }
}

/// Runs one continuous multi-page Dreaming consolidation, acquiring `dream.lock`.
pub async fn run_once(
    settings: &Settings,
    activity: &Activity,
    trigger: Trigger,
    stream: bool,
) -> Result<Report> {
    agent::prepare(settings)?;
    let Some(run_lock) = acquire_run_lock(&settings.home)? else {
        return Ok(Report::skipped(
            "another Dreaming run is already in progress",
        ));
    };
    run_with_lock(settings, activity, trigger, stream, &run_lock).await
}

/// Runs continuous multi-page Dreaming while the caller already holds `dream.lock`
/// (used by both `run_once` and `lifecycle::tick_daily_lifecycle`).
pub(crate) async fn run_with_lock(
    settings: &Settings,
    activity: &Activity,
    trigger: Trigger,
    stream: bool,
    _run_lock: &std::fs::File,
) -> Result<Report> {
    agent::prepare(settings)?;
    let mut checkpoint = load(&settings.home)?;
    let first_page = collect(settings, &checkpoint)?;
    let force = matches!(trigger, Trigger::Manual { force: true });

    if first_page.sessions == 0 && !force {
        // Advance past any metadata-only/compaction-only trailing offsets without calling the model.
        for (name, pos) in &first_page.positions {
            checkpoint.positions.insert(name.clone(), *pos);
        }
        checkpoint.last_attempt_ms = now_ms();
        checkpoint.last_status = Status::Skipped.as_str().to_owned();
        save(&settings.home, &checkpoint)?;
        return Ok(Report::skipped(if first_page.warnings.is_empty() {
            "no new experience to consolidate".to_owned()
        } else {
            format!(
                "no new experience to consolidate ({})",
                first_page.warnings.join("; ")
            )
        }));
    }

    let mark = activity.mark();
    if activity.is_busy() || activity.mark() != mark {
        return Ok(Report::skipped("the user is active"));
    }

    let started = now_ms();
    let run_id = next_run_id(&settings.home, started);
    let prior_status = checkpoint.last_status.clone();

    // Record the attempt before touching the workspace: if this process dies
    // mid-page, the next run sees `running` and checks existing docs before writing.
    checkpoint.last_attempt_ms = started;
    checkpoint.last_status = RUNNING_STATUS.to_owned();
    checkpoint.last_run_id = run_id.clone();
    save(&settings.home, &checkpoint)?;

    let mut report = Report {
        status: Status::Completed,
        reason: String::new(),
        run_id: run_id.clone(),
        sessions: 0,
        turns: 0,
        bytes: 0,
        pages: 0,
        model_calls: 0,
        tool_calls: 0,
        compactions: 0,
        summary: String::new(),
    };
    let mut touched_sessions = std::collections::BTreeSet::new();
    let mut advanced_positions: BTreeMap<String, Position> = BTreeMap::new();
    let mut current_page = Some(first_page);

    loop {
        let page = match current_page.take() {
            Some(p) => p,
            None => {
                let next_page = collect(settings, &checkpoint)?;
                if next_page.sessions == 0 {
                    // Advance any metadata-only trailing bytes cleanly.
                    if !next_page.positions.is_empty() {
                        for (name, pos) in next_page.positions {
                            checkpoint.positions.insert(name.clone(), pos);
                            advanced_positions.insert(name, pos);
                        }
                        save(&settings.home, &checkpoint)?;
                    }
                    break;
                }
                next_page
            }
        };

        for warning in &page.warnings {
            eprintln!("{}", tr("dream.note.warning", &[("warning", warning)]));
        }

        let page_num = report.pages + 1;
        let prompt = experience_prompt(&page, &checkpoint, &prior_status, started, page_num);
        let options = RunOptions {
            cancel: Some((activity.clone(), mark)),
        };

        // NO wall-clock timeout, NO model-call cap, NO tool-call cap!
        // Context Compaction runs automatically inside `agent::run_prompt` if
        // Dreaming's working memory approaches the model's context window.
        let outcome = agent::run_prompt(
            settings,
            Mode::Dreaming,
            &dreams_dir(&settings.home),
            &run_id,
            &prompt,
            stream,
            options,
        )
        .await;

        match outcome {
            Ok(turn) => {
                report.pages += 1;
                report.turns += page.turns;
                report.bytes += page.bytes;
                report.model_calls += turn.model_calls;
                report.tool_calls += turn.tool_calls;
                report.compactions += turn.compactions;
                if !turn.reply.trim().is_empty() {
                    if !report.summary.is_empty() {
                        report.summary.push('\n');
                    }
                    report.summary.push_str(turn.reply.trim());
                }
                // Commit THIS page's checkpoint ONLY after the page completed cleanly!
                // Compaction inside `run_prompt` never touches `checkpoint`.
                for (name, position) in &page.positions {
                    touched_sessions.insert(name.clone());
                    checkpoint.positions.insert(name.clone(), *position);
                    advanced_positions.insert(name.clone(), *position);
                }
                save(&settings.home, &checkpoint)?;

                if page.sessions == 0 || !page.more_pages {
                    // Check if any additional unprocessed sessions remain beyond this page.
                    if page.sessions == 0 {
                        break;
                    }
                }
            }
            Err(error) => {
                report.status = if is_cancelled(&error) {
                    Status::Cancelled
                } else {
                    Status::Failed
                };
                report.reason = error.to_string();
                break;
            }
        }
    }

    report.sessions = touched_sessions.len();
    let finished = now_ms();
    checkpoint.last_attempt_ms = started;
    checkpoint.last_status = report.status.as_str().to_owned();
    checkpoint.last_run_id = run_id.clone();
    if report.status == Status::Completed {
        checkpoint.last_success_ms = finished;
    }
    save(&settings.home, &checkpoint)?;
    write_run_record(
        settings,
        &report,
        trigger,
        started,
        finished,
        &advanced_positions,
    )?;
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

pub(crate) fn acquire_run_lock(home: &Path) -> Result<Option<std::fs::File>> {
    std::fs::create_dir_all(home)?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(home.join(LOCK_FILE))?;
    Ok(file.try_lock_exclusive().ok().map(|_| file))
}

/// True when a Dreaming or daily rotation run currently holds the run lock.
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
    advanced_positions: &BTreeMap<String, Position>,
) -> Result<()> {
    if report.run_id.is_empty() {
        return Ok(());
    }
    let dir = dreams_dir(&settings.home);
    std::fs::create_dir_all(&dir)?;
    let positions: serde_json::Map<String, Value> = advanced_positions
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
        "pages": report.pages,
        "experience_bytes": report.bytes,
        "model_calls": report.model_calls,
        "tool_calls": report.tool_calls,
        "compactions": report.compactions,
        "advanced_positions": positions,
    });
    crate::auth::write_private(
        &dir,
        &format!("{}.json", report.run_id),
        &serde_json::to_vec_pretty(&record)?,
    )
}

fn experience_prompt(
    experience: &Experience,
    checkpoint: &Checkpoint,
    prior_status: &str,
    started: u64,
    page_num: usize,
) -> String {
    let mut prompt = if page_num == 1 {
        let mut p = format!("本次整理开始于 {}。\n", format_utc(started));
        if checkpoint.last_success_ms == 0 {
            p.push_str("这是第一次整理，之前没有已巩固的记忆。\n");
        } else {
            p.push_str(&format!(
                "上一次成功整理是在 {}。\n",
                format_utc(checkpoint.last_success_ms)
            ));
        }
        if matches!(prior_status, "failed" | "cancelled") || prior_status == RUNNING_STATUS {
            p.push_str(&format!(
                "注意：上一次整理没有正常结束（{}），可能已经改过部分记忆文档或 skills/。动手之前先检查相关文档和现有 skills/，避免重复创建或重复写入。\n",
                prior_status
            ));
        }
        p
    } else {
        format!("继续本次整理：第 {page_num} 页未处理经历。\n")
    };

    if experience.sessions == 0 {
        prompt.push_str(
            "\n自上次整理以来没有新的经历记录。这次不要凭空编造内容；\
             只有在明显能改善现有文档结构、合并重复技能或修正矛盾时才做少量修改，否则直接说明无需整理。\n",
        );
        return prompt;
    }
    prompt.push_str(&format!(
        "\n以下是待整理的经历（第 {page_num} 页，共 {} 条记录，来自 {} 个会话）：\n{}\n",
        experience.turns, experience.sessions, experience.digest
    ));
    if experience.more_pages {
        prompt.push_str(
            "\n（后面还有更多待整理经历，处理完本页并简短总结后，运行时会自动继续送入下一页。）\n",
        );
    }
    prompt.push_str(
        "\n请按 DREAM.md 和系统规则整理这些经历：同时关注陈述性记忆（USER.md / MEMORY.md / 主题文档）与程序性记忆（skills/ 中的标准 Agent Skills）。只更新确实有真实依据的内容，不要全量重写，不要修改 imported-skills/，也不要执行任何外部业务操作。完成后用几行说明本页改了什么（若无需改动也请直接说明）。\n",
    );
    prompt
}

/// Background daily rotation & Dreaming scheduler used by `nico serve`.
///
/// Awake always takes priority. Even when `dream.enabled = false`, daily Session
/// Rotation still runs on schedule without advancing Dreaming checkpoints.
/// Re-reads the model-selection fields of a live configuration.
fn refresh_model_selection(settings: &mut Settings) {
    match crate::config::Config::load() {
        Ok(config) => settings.refresh_model_selection(&config),
        Err(error) => eprintln!(
            "{}",
            tr(
                "model.runtime.config_unreadable",
                &[("error", &crate::setup::one_line(&error))]
            )
        ),
    }
}

pub async fn scheduler(settings: Settings, activity: Activity, shutdown: watch::Receiver<bool>) {
    scheduler_with_clock(settings, activity, shutdown, Arc::new(SystemClock)).await;
}

pub async fn scheduler_with_clock(
    mut settings: Settings,
    activity: Activity,
    mut shutdown: watch::Receiver<bool>,
    clock: Arc<dyn Clock>,
) {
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
        // A model chosen from the CLI or from WeChat between two passes applies to
        // the next pass; a pass already running keeps the selection it started with.
        refresh_model_selection(&mut settings);
        match lifecycle::tick_daily_lifecycle(&settings, &activity, clock.as_ref()).await {
            Ok(TickOutcome::UpToDate) => {
                let now = clock.now_ms();
                let daily = lifecycle::load(&settings.home).unwrap_or_default();
                let due = lifecycle::next_rotation_ms(&settings.dream, &daily, now)
                    .unwrap_or_else(|_| now.saturating_add(3_600_000));
                next = at(due, now);
            }
            Ok(TickOutcome::DeferredBusy { .. }) | Ok(TickOutcome::WaitingIdle { .. }) => {
                next = after(30);
            }
            Ok(TickOutcome::Locked) => {
                next = after(60);
            }
            Ok(TickOutcome::YieldedToUser { .. }) => {
                eprintln!(
                    "{}",
                    tr("dream.sched.yielded", &[("reason", &"user activity")])
                );
                next = after(30);
            }
            Ok(TickOutcome::DreamFailed { reason, .. }) => {
                eprintln!("{}", tr("dream.sched.failed", &[("error", &reason)]));
                next = after(RETRY_SECS);
            }
            Ok(TickOutcome::Rotated {
                day,
                archived_sessions,
                dream_status,
            }) => {
                let status_str = dream_status.map(Status::as_str).unwrap_or("disabled");
                eprintln!(
                    "{}",
                    tr(
                        "dream.sched.rotated",
                        &[
                            ("day", &day),
                            ("archived", &archived_sessions),
                            ("dream", &status_str),
                        ]
                    )
                );
                let now = clock.now_ms();
                let daily = lifecycle::load(&settings.home).unwrap_or_default();
                let due = lifecycle::next_rotation_ms(&settings.dream, &daily, now)
                    .unwrap_or_else(|_| now.saturating_add(3_600_000));
                next = at(due, now);
            }
            Err(error) => {
                eprintln!("{}", tr("dream.sched.failed", &[("error", &error)]));
                next = after(RETRY_SECS);
            }
        }
    }
}

fn at(target_ms: u64, now: u64) -> tokio::time::Instant {
    let delta = target_ms.saturating_sub(now);
    // Re-check at least hourly so system clock adjustments or DST edges are picked up cleanly.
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

/// Logs a human-friendly completion summary for `nico dream`.
pub fn format_cli_completed(report: &Report) -> String {
    let records = tn("dream.plural.records", report.turns as u64, &[]);
    let sessions = tn("dream.plural.sessions", report.sessions as u64, &[]);
    let model_calls = tn("dream.plural.model_calls", report.model_calls, &[]);
    let tool_calls = tn("dream.plural.tool_calls", report.tool_calls, &[]);
    tr(
        "dream.cli.completed",
        &[
            ("run_id", &report.run_id),
            ("records", &records),
            ("sessions", &sessions),
            ("model_calls", &model_calls),
            ("tool_calls", &tool_calls),
        ],
    )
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
            models: crate::config::ModelsConfig::default(),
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
            last_run_id: "dream-1".into(),
        };
        save(dir.path(), &checkpoint).unwrap();
        let loaded = load(dir.path()).unwrap();
        assert_eq!(loaded.positions["a.jsonl"].bytes, 42);
        assert_eq!(loaded.positions["a.jsonl"].turns, 3);
        assert_eq!(loaded.last_success_ms, 7);
        assert_eq!(loaded.last_status, "completed");
        assert_eq!(loaded.last_run_id, "dream-1");
    }

    #[test]
    fn collection_is_incremental_across_active_and_archived() {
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
    fn several_sessions_are_drained_across_pages_without_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = settings(dir.path());
        settings.dream.experience_page_bytes = 1024;
        session::ensure_root(&settings.sessions).unwrap();
        for name in ["a", "b"] {
            let record = session::Session::open(&settings.sessions, name).unwrap();
            record
                .append(&[json!({"role":"user","content":"经历内容".repeat(60)})])
                .unwrap();
        }
        let mut checkpoint = Checkpoint::default();
        let mut advanced = Vec::new();
        for _ in 0..4 {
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
    fn prompt_states_the_window_and_pagination() {
        let experience = Experience {
            digest: "\n[1] user: hi\n".into(),
            sessions: 1,
            turns: 2,
            bytes: 14,
            warnings: Vec::new(),
            positions: BTreeMap::new(),
            more_pages: true,
        };
        let checkpoint = Checkpoint {
            last_success_ms: 1_767_225_600_000,
            ..Checkpoint::default()
        };
        let prompt = experience_prompt(&experience, &checkpoint, "", 1_767_312_000_000, 1);
        assert!(prompt.contains("2026-01-01T00:00:00Z"));
        assert!(prompt.contains("下一页"));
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
    fn run_lock_is_exclusive() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire_run_lock(dir.path()).unwrap();
        assert!(first.is_some());
        assert!(acquire_run_lock(dir.path()).unwrap().is_none());
        drop(first);
        assert!(acquire_run_lock(dir.path()).unwrap().is_some());
    }

    #[tokio::test]
    async fn skipped_reports_do_not_advance_the_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings(dir.path());
        agent::prepare(&settings).unwrap();
        let report = run_once(
            &settings,
            &Activity::new(),
            Trigger::Manual { force: false },
            false,
        )
        .await
        .unwrap();
        assert_eq!(report.status, Status::Skipped);
        let cp = load(&settings.home).unwrap();
        assert_eq!(cp.last_status, "skipped");
        assert!(cp.positions.is_empty());
    }
}
