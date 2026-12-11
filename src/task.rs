//! Incremental long-task persistence, crash recovery, and cross-process cancellation.
//!
//! Each active or recent session task leaves a lightweight JSON state document
//! at `<state>/tasks/<session>.json` (`0600`, atomically updated at every phase
//! and tool boundary). Combined with append-only `<session>.jsonl` and
//! `<session>.tools.jsonl`, Nico distinguishes cleanly between:
//! - completed operations (never re-run),
//! - not-yet-started operations (safe to run on recovery),
//! - finished-but-unrecorded tool results (replayed from `.tools.jsonl` without re-running),
//! - in-flight side-effectful operations with unknown outcome (never blindly re-executed;
//!   marked `blocked` with `needs_confirmation = true`).

use crate::{
    runtime::now_ms,
    session::{self, Session},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

const TASKS_DIR: &str = "tasks";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskPhase {
    CallingModel,
    ExecutingTool,
    Compacting,
    Completed,
    Cancelled,
    Blocked,
}

impl TaskPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CallingModel => "calling_model",
            Self::ExecutingTool => "executing_tool",
            Self::Compacting => "compacting",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Blocked => "blocked",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "calling_model" => Self::CallingModel,
            "executing_tool" => Self::ExecutingTool,
            "compacting" => Self::Compacting,
            "completed" => Self::Completed,
            "cancelled" => Self::Cancelled,
            "blocked" => Self::Blocked,
            _ => Self::Blocked,
        }
    }

    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::CallingModel | Self::ExecutingTool | Self::Compacting
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolSideEffect {
    /// Pure local read; idempotent and safe to re-execute if interrupted.
    ReadOnly,
    /// Local workspace file mutation (`write`, `edit`).
    WorkspaceMutation,
    /// Arbitrary shell or network call (`bash`, `web_search`, `web_fetch`);
    /// may have external side effects and must NEVER be blindly re-executed.
    External,
}

impl ToolSideEffect {
    pub fn classify(tool_name: &str) -> Self {
        match tool_name {
            "read" => Self::ReadOnly,
            "write" | "edit" => Self::WorkspaceMutation,
            _ => Self::External,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::WorkspaceMutation => "workspace_mutation",
            Self::External => "external",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "read_only" => Self::ReadOnly,
            "workspace_mutation" => Self::WorkspaceMutation,
            _ => Self::External,
        }
    }

    pub fn safe_to_auto_retry_if_interrupted(self) -> bool {
        self == Self::ReadOnly
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolCallStatus {
    Pending,
    InFlight,
    Completed,
    UnknownOutcome,
}

impl ToolCallStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InFlight => "in_flight",
            Self::Completed => "completed",
            Self::UnknownOutcome => "unknown_outcome",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "pending" => Self::Pending,
            "in_flight" => Self::InFlight,
            "completed" => Self::Completed,
            _ => Self::UnknownOutcome,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolStep {
    pub call_id: String,
    pub name: String,
    pub arguments: String,
    pub side_effect: ToolSideEffect,
    pub status: ToolCallStatus,
    pub started_ms: u64,
    pub finished_ms: u64,
}

impl ToolStep {
    fn to_json(&self) -> Value {
        json!({
            "call_id": self.call_id,
            "name": self.name,
            "arguments": self.arguments,
            "side_effect": self.side_effect.as_str(),
            "status": self.status.as_str(),
            "started_ms": self.started_ms,
            "finished_ms": self.finished_ms,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            call_id: v["call_id"].as_str()?.to_owned(),
            name: v["name"].as_str()?.to_owned(),
            arguments: v["arguments"].as_str().unwrap_or("").to_owned(),
            side_effect: ToolSideEffect::parse(v["side_effect"].as_str().unwrap_or("external")),
            status: ToolCallStatus::parse(v["status"].as_str().unwrap_or("unknown_outcome")),
            started_ms: v["started_ms"].as_u64().unwrap_or(0),
            finished_ms: v["finished_ms"].as_u64().unwrap_or(0),
        })
    }
}

/// Persistent execution state for one task inside a session.
#[derive(Clone, Debug)]
pub struct TaskRecord {
    pub task_id: String,
    pub session_id: String,
    pub mode: String,
    pub phase: TaskPhase,
    pub pid: u32,
    pub started_ms: u64,
    pub updated_ms: u64,
    pub finished_ms: u64,
    pub user_prompt_preview: String,
    pub model_calls: u64,
    pub tool_calls: u64,
    pub compactions: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub pending_tools: Vec<ToolStep>,
    pub blocked_reason: Option<String>,
    pub needs_confirmation: bool,
    pub provider: String,
    pub model: String,
    /// Wire effort the task started with (`auto` = omitted); empty in records written before v0.6.2.
    pub effort: String,
}

impl TaskRecord {
    pub fn new(session_id: &str, mode: &str, prompt: &str, provider: &str, model: &str) -> Self {
        let now = now_ms();
        Self {
            task_id: format!("task-{now}-{}", std::process::id()),
            session_id: session_id.to_owned(),
            mode: mode.to_owned(),
            phase: TaskPhase::CallingModel,
            pid: std::process::id(),
            started_ms: now,
            updated_ms: now,
            finished_ms: 0,
            user_prompt_preview: session::truncate_chars(&session::collapse(prompt), 160),
            model_calls: 0,
            tool_calls: 0,
            compactions: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            pending_tools: Vec::new(),
            blocked_reason: None,
            needs_confirmation: false,
            provider: provider.to_owned(),
            model: model.to_owned(),
            effort: String::new(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "version": 1,
            "task_id": self.task_id,
            "session_id": self.session_id,
            "mode": self.mode,
            "phase": self.phase.as_str(),
            "pid": self.pid,
            "started_ms": self.started_ms,
            "updated_ms": self.updated_ms,
            "finished_ms": self.finished_ms,
            "user_prompt_preview": self.user_prompt_preview,
            "model_calls": self.model_calls,
            "tool_calls": self.tool_calls,
            "compactions": self.compactions,
            "total_input_tokens": self.total_input_tokens,
            "total_output_tokens": self.total_output_tokens,
            "pending_tools": self.pending_tools.iter().map(ToolStep::to_json).collect::<Vec<_>>(),
            "blocked_reason": self.blocked_reason,
            "needs_confirmation": self.needs_confirmation,
            "provider": self.provider,
            "model": self.model,
            "effort": self.effort,
        })
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        let pending_tools = v["pending_tools"]
            .as_array()
            .map(|arr| arr.iter().filter_map(ToolStep::from_json).collect())
            .unwrap_or_default();
        Some(Self {
            task_id: v["task_id"].as_str()?.to_owned(),
            session_id: v["session_id"].as_str()?.to_owned(),
            mode: v["mode"].as_str().unwrap_or("awake").to_owned(),
            phase: TaskPhase::parse(v["phase"].as_str().unwrap_or("blocked")),
            pid: v["pid"].as_u64().unwrap_or(0) as u32,
            started_ms: v["started_ms"].as_u64().unwrap_or(0),
            updated_ms: v["updated_ms"].as_u64().unwrap_or(0),
            finished_ms: v["finished_ms"].as_u64().unwrap_or(0),
            user_prompt_preview: v["user_prompt_preview"].as_str().unwrap_or("").to_owned(),
            model_calls: v["model_calls"].as_u64().unwrap_or(0),
            tool_calls: v["tool_calls"].as_u64().unwrap_or(0),
            compactions: v["compactions"].as_u64().unwrap_or(0),
            total_input_tokens: v["total_input_tokens"].as_u64().unwrap_or(0),
            total_output_tokens: v["total_output_tokens"].as_u64().unwrap_or(0),
            pending_tools,
            blocked_reason: v["blocked_reason"].as_str().map(str::to_owned),
            needs_confirmation: v["needs_confirmation"].as_bool().unwrap_or(false),
            provider: v["provider"].as_str().unwrap_or("").to_owned(),
            model: v["model"].as_str().unwrap_or("").to_owned(),
            effort: v["effort"].as_str().unwrap_or("").to_owned(),
        })
    }
}

pub fn tasks_dir(home: &Path) -> PathBuf {
    home.join(TASKS_DIR)
}

pub fn task_path(home: &Path, session_id: &str) -> PathBuf {
    tasks_dir(home).join(format!("{session_id}.json"))
}

pub fn cancel_flag_path(home: &Path, session_id: &str) -> PathBuf {
    tasks_dir(home).join(format!("{session_id}.cancel"))
}

pub fn save(home: &Path, task: &TaskRecord) -> Result<()> {
    let dir = tasks_dir(home);
    fs::create_dir_all(&dir)?;
    let bytes = serde_json::to_vec_pretty(&task.to_json())?;
    crate::auth::write_private(&dir, &format!("{}.json", task.session_id), &bytes)
}

pub fn load(home: &Path, session_id: &str) -> Result<Option<TaskRecord>> {
    let path = task_path(home, session_id);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    let val: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    Ok(TaskRecord::from_json(&val))
}

/// Lists all persisted task records in `<state>/tasks/`, sorted newest first.
pub fn list_all(home: &Path) -> Result<Vec<TaskRecord>> {
    let dir = tasks_dir(home);
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut tasks = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if let Some(task) = TaskRecord::from_json(&val) {
            tasks.push(task);
        }
    }
    tasks.sort_by_key(|a| std::cmp::Reverse(a.updated_ms));
    Ok(tasks)
}

/// Requests cancellation for a running task across process boundaries.
///
/// Uses an ordinary file (`<state>/tasks/<session>.cancel`) so no IPC socket or
/// daemon is needed. If `session_id` is `None`, targets the most recently updated
/// active task (or returns `None` if no active task exists).
pub fn request_cancel(home: &Path, session_id: Option<&str>) -> Result<Option<String>> {
    let target = match session_id {
        Some(id) => {
            session::validate_name(id)?;
            Some(id.to_owned())
        }
        None => list_all(home)?
            .into_iter()
            .find(|t| t.phase.is_active())
            .map(|t| t.session_id),
    };
    let Some(target) = target else {
        return Ok(None);
    };
    let dir = tasks_dir(home);
    fs::create_dir_all(&dir)?;
    let payload = json!({
        "session_id": target,
        "requested_ms": now_ms(),
        "requested_by_pid": std::process::id(),
    });
    crate::auth::write_private(
        &dir,
        &format!("{target}.cancel"),
        &serde_json::to_vec(&payload)?,
    )?;
    Ok(Some(target))
}

/// True when a cross-process cancellation file exists for `session_id`.
pub fn is_cancel_requested(home: &Path, session_id: &str) -> bool {
    cancel_flag_path(home, session_id).exists()
}

/// Clears any stale or consumed cancel flag for `session_id`.
pub fn clear_cancel_flag(home: &Path, session_id: &str) {
    let _ = fs::remove_file(cancel_flag_path(home, session_id));
}

/// Result of inspecting an unfinished task after a crash or restart.
#[derive(Debug)]
pub enum RecoveryPlan {
    /// No unfinished task exists for this session.
    NoneNeeded,
    /// Crashed during model call or compaction: safe to resume at the next model call.
    ResumeFromModelCall(TaskRecord),
    /// Crashed during a tool batch, with every interrupted tool either already
    /// finished in `.tools.jsonl`, strictly read-only, or not yet started.
    ResumeToolBatch {
        task: TaskRecord,
        /// `(call_id, result_text, is_error)` recovered from `<session>.tools.jsonl`
        /// that must be persisted into `<session>.jsonl` without re-executing.
        recovered_results: Vec<(String, String, bool)>,
        /// Remaining tool calls that were never started (or pure `read` calls) and
        /// are safe to execute now.
        runnable_calls: Vec<ToolStep>,
    },
    /// Crashed while a potentially side-effectful tool was in flight with no
    /// recorded completion. Must NOT be blindly re-executed.
    BlockedNeedsConfirmation {
        task: TaskRecord,
        unknown_calls: Vec<ToolStep>,
    },
}

/// Inspects `<state>/tasks/<session>.json` together with `<session>.jsonl` and
/// `<session>.tools.jsonl` to determine a safe, side-effect-aware recovery plan.
pub fn inspect_recovery(home: &Path, store: &Session, session_id: &str) -> Result<RecoveryPlan> {
    let Some(mut task) = load(home, session_id)? else {
        return Ok(RecoveryPlan::NoneNeeded);
    };
    if task.phase == TaskPhase::Blocked && task.needs_confirmation {
        let unknown_calls: Vec<ToolStep> = task
            .pending_tools
            .iter()
            .filter(|s| {
                matches!(
                    s.status,
                    ToolCallStatus::InFlight | ToolCallStatus::UnknownOutcome
                )
            })
            .cloned()
            .collect();
        return Ok(RecoveryPlan::BlockedNeedsConfirmation {
            task,
            unknown_calls,
        });
    }
    if !task.phase.is_active() {
        return Ok(RecoveryPlan::NoneNeeded);
    }

    // Check which tool_call_ids already have persisted `role: "tool"` messages in the session.
    let active = store.load_active_context()?;
    let mut persisted_tool_ids = std::collections::BTreeSet::new();
    for entry in &active.messages {
        if entry.message["role"].as_str() == Some("tool")
            && let Some(id) = entry.message["tool_call_id"].as_str()
        {
            persisted_tool_ids.insert(id.to_owned());
        }
    }

    if task.phase == TaskPhase::CallingModel || task.phase == TaskPhase::Compacting {
        // Double-check if the last persisted message was an assistant message with
        // unfulfilled tool calls (e.g. crash between appending assistant msg and saving task state).
        if let Some(last) = active.messages.last()
            && last.message["role"].as_str() == Some("assistant")
            && let Some(calls) = last.message["tool_calls"].as_array()
            && !calls.is_empty()
        {
            let mut steps = Vec::new();
            for call in calls {
                let id = call["id"].as_str().unwrap_or("").to_owned();
                let name = call["function"]["name"].as_str().unwrap_or("").to_owned();
                let args = call["function"]["arguments"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned();
                if persisted_tool_ids.contains(&id) {
                    continue;
                }
                steps.push(ToolStep {
                    call_id: id,
                    side_effect: ToolSideEffect::classify(&name),
                    name,
                    arguments: args,
                    status: ToolCallStatus::Pending,
                    started_ms: 0,
                    finished_ms: 0,
                });
            }
            if !steps.is_empty() {
                task.phase = TaskPhase::ExecutingTool;
                task.pending_tools = steps;
                return resolve_tool_batch_recovery(home, store, task, &persisted_tool_ids);
            }
        }
        return Ok(RecoveryPlan::ResumeFromModelCall(task));
    }

    resolve_tool_batch_recovery(home, store, task, &persisted_tool_ids)
}

fn resolve_tool_batch_recovery(
    home: &Path,
    store: &Session,
    mut task: TaskRecord,
    persisted_tool_ids: &std::collections::BTreeSet<String>,
) -> Result<RecoveryPlan> {
    let call_ids: Vec<&str> = task
        .pending_tools
        .iter()
        .map(|s| s.call_id.as_str())
        .collect();
    let finish_events = store.find_tool_finish_events(&call_ids)?;

    let mut recovered_results = Vec::new();
    let mut runnable_calls = Vec::new();
    let mut unknown_calls = Vec::new();

    for step in &mut task.pending_tools {
        if persisted_tool_ids.contains(&step.call_id) {
            step.status = ToolCallStatus::Completed;
            continue;
        }
        if let Some(event) = finish_events.get(&step.call_id) {
            // Tool finished and logged its output in `.tools.jsonl`, but crashed
            // before appending the `role: "tool"` message to `.jsonl`.
            let text = event["result"].as_str().unwrap_or("").to_owned();
            let is_error = event["is_error"].as_bool().unwrap_or(false);
            step.status = ToolCallStatus::Completed;
            recovered_results.push((step.call_id.clone(), text, is_error));
            continue;
        }
        match step.status {
            ToolCallStatus::Completed => {
                // Marked completed in task state yet missing from session: rare edge;
                // treat as unknown if side-effectful, runnable if read-only.
                if step.side_effect.safe_to_auto_retry_if_interrupted() {
                    runnable_calls.push(step.clone());
                } else {
                    step.status = ToolCallStatus::UnknownOutcome;
                    unknown_calls.push(step.clone());
                }
            }
            ToolCallStatus::Pending => {
                // Never started execution: safe to execute on recovery.
                runnable_calls.push(step.clone());
            }
            ToolCallStatus::InFlight | ToolCallStatus::UnknownOutcome => {
                if step.side_effect.safe_to_auto_retry_if_interrupted() {
                    step.status = ToolCallStatus::Pending;
                    runnable_calls.push(step.clone());
                } else {
                    step.status = ToolCallStatus::UnknownOutcome;
                    unknown_calls.push(step.clone());
                }
            }
        }
    }

    if !unknown_calls.is_empty() {
        let names: Vec<String> = unknown_calls
            .iter()
            .map(|c| format!("{} (call_id={})", c.name, c.call_id))
            .collect();
        task.phase = TaskPhase::Blocked;
        task.needs_confirmation = true;
        task.blocked_reason = Some(format!(
            "Interrupted during potentially side-effectful tool execution ({}); outcome is unknown and will not be blindly re-executed. Inspect state before retrying.",
            names.join(", ")
        ));
        task.updated_ms = now_ms();
        let _ = save(home, &task);
        return Ok(RecoveryPlan::BlockedNeedsConfirmation {
            task,
            unknown_calls,
        });
    }

    if recovered_results.is_empty() && runnable_calls.is_empty() {
        return Ok(RecoveryPlan::ResumeFromModelCall(task));
    }

    Ok(RecoveryPlan::ResumeToolBatch {
        task,
        recovered_results,
        runnable_calls,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_distinguishes_pending_finished_and_unknown_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("state");
        let sessions = dir.path().join("sessions");
        let store = Session::open(&sessions, "s1").unwrap();

        // 1. Crash during model call -> ResumeFromModelCall
        let mut t = TaskRecord::new("s1", "awake", "do work", "deepseek", "deepseek-chat");
        t.phase = TaskPhase::CallingModel;
        save(&home, &t).unwrap();
        assert!(matches!(
            inspect_recovery(&home, &store, "s1").unwrap(),
            RecoveryPlan::ResumeFromModelCall(_)
        ));

        // 2. Crash after tool finished in `.tools.jsonl` but before `.jsonl` append -> Replay!
        store
            .tool_event(&json!({
                "state": "finished",
                "call_id": "c1",
                "name": "bash",
                "result": "ok-output"
            }))
            .unwrap();
        t.phase = TaskPhase::ExecutingTool;
        t.pending_tools = vec![
            ToolStep {
                call_id: "c1".into(),
                name: "bash".into(),
                arguments: r#"{"command":"echo ok"}"#.into(),
                side_effect: ToolSideEffect::External,
                status: ToolCallStatus::InFlight,
                started_ms: 1,
                finished_ms: 0,
            },
            ToolStep {
                call_id: "c2".into(),
                name: "read".into(),
                arguments: r#"{"path":"MEMORY.md"}"#.into(),
                side_effect: ToolSideEffect::ReadOnly,
                status: ToolCallStatus::Pending,
                started_ms: 0,
                finished_ms: 0,
            },
        ];
        save(&home, &t).unwrap();
        match inspect_recovery(&home, &store, "s1").unwrap() {
            RecoveryPlan::ResumeToolBatch {
                recovered_results,
                runnable_calls,
                ..
            } => {
                assert_eq!(recovered_results.len(), 1);
                assert_eq!(recovered_results[0].0, "c1");
                assert_eq!(recovered_results[0].1, "ok-output");
                assert_eq!(runnable_calls.len(), 1);
                assert_eq!(runnable_calls[0].call_id, "c2");
            }
            other => panic!("expected ResumeToolBatch, got {other:?}"),
        }

        // 3. Crash while side-effectful bash tool was InFlight with NO finish event -> Blocked!
        t.pending_tools = vec![ToolStep {
            call_id: "c3".into(),
            name: "bash".into(),
            arguments: r#"{"command":"curl -X POST ..."}"#.into(),
            side_effect: ToolSideEffect::External,
            status: ToolCallStatus::InFlight,
            started_ms: 2,
            finished_ms: 0,
        }];
        save(&home, &t).unwrap();
        match inspect_recovery(&home, &store, "s1").unwrap() {
            RecoveryPlan::BlockedNeedsConfirmation {
                task,
                unknown_calls,
            } => {
                assert_eq!(task.phase, TaskPhase::Blocked);
                assert!(task.needs_confirmation);
                assert_eq!(unknown_calls.len(), 1);
                assert_eq!(unknown_calls[0].call_id, "c3");
            }
            other => panic!("expected BlockedNeedsConfirmation, got {other:?}"),
        }
    }

    #[test]
    fn records_without_an_effort_field_still_load() {
        // A task written before v0.6.2 has no `effort`; it must resume as `auto`
        // rather than failing or inventing a level.
        let legacy = json!({
            "version": 1,
            "session_id": "s",
            "task_id": "t",
            "mode": "awake",
            "prompt": "p",
            "phase": "calling_model",
            "provider": "deepseek",
            "model": "deepseek-flash",
        });
        let record = TaskRecord::from_json(&legacy).unwrap();
        assert_eq!(record.effort, "");
        assert_eq!(record.provider, "deepseek");
        assert_eq!(record.model, "deepseek-flash");
    }

    #[test]
    fn cross_process_cancel_flag_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("state");
        let t = TaskRecord::new("active-1", "awake", "long job", "deepseek", "deepseek-chat");
        save(&home, &t).unwrap();
        let cancelled = request_cancel(&home, None).unwrap();
        assert_eq!(cancelled.as_deref(), Some("active-1"));
        assert!(is_cancel_requested(&home, "active-1"));
        clear_cancel_flag(&home, "active-1");
        assert!(!is_cancel_requested(&home, "active-1"));
    }
}
