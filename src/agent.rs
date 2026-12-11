use crate::{
    auth,
    compaction::{self, CompactionReason},
    config::{Config, ContextConfig, DreamConfig, ModelsConfig, SkillsConfig},
    context::{
        ContextWindowSource, TokenUsage, UsageAnchor, estimate_request_tokens, is_context_overflow,
    },
    effort::EffortStatus,
    i18n::{t, tr},
    model, models, openai,
    runtime::{Activity, RunCancelled, is_cancelled, lock_workspace, now_ms},
    session::{self, CompactionRecord, IndexedMessage},
    skills,
    task::{self, RecoveryPlan, TaskPhase, TaskRecord, ToolCallStatus, ToolSideEffect, ToolStep},
    tools, workspace,
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// Awake serves interaction; Dreaming consolidates experience into knowledge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Awake,
    Dreaming,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Awake => "awake",
            Self::Dreaming => "dreaming",
        }
    }
}

/// Provider, model and reasoning effort for one run.
///
/// `effort` is the *configured* value (`auto` by default). What a request
/// actually carries is decided by [`ModelChoice::effort_resolution`] against the
/// model's capabilities, so a level that suits one model is never forwarded
/// blindly to another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChoice {
    pub provider: String,
    pub model: String,
    pub effort: String,
    /// `Some((provider, model))` when `effort` was inherited from another role's
    /// model (Dreaming/Compaction inheriting from Awake) rather than configured here.
    pub inherited_from: Option<(String, String)>,
}

impl ModelChoice {
    /// Compares the configured effort with what `caps` says this model supports.
    pub fn effort_resolution(
        &self,
        caps: &crate::context::ModelCapabilities,
    ) -> crate::effort::EffortResolution {
        crate::effort::resolve(
            &self.effort,
            self.inherited_from
                .as_ref()
                .map(|(provider, model)| (provider.as_str(), model.as_str())),
            caps,
        )
    }
}

#[derive(Clone)]
pub struct Settings {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub timeout: u64,
    pub home: PathBuf,
    pub workspace: PathBuf,
    pub sessions: PathBuf,
    pub deepseek_base: String,
    pub openai_base: String,
    pub openai_auth_base: String,
    pub allow_write: bool,
    pub context: ContextConfig,
    pub models: ModelsConfig,
    pub dream: DreamConfig,
    pub skills: SkillsConfig,
    pub web_enabled: bool,
    #[cfg(test)]
    pub(crate) web_test_base: Option<String>,
    /// Test/override credentials directory; production uses the XDG store.
    pub credentials_dir: Option<PathBuf>,
    /// Supplied by tests; production resolves the key from the private store.
    pub deepseek_key: Option<String>,
}

impl Settings {
    pub fn from_config(config: &Config) -> Self {
        Self {
            provider: config.provider.clone(),
            model: config.model.clone(),
            effort: config.effort.clone(),
            timeout: config.timeout,
            home: config.home.clone(),
            workspace: config.workspace.clone(),
            sessions: config.sessions.clone(),
            deepseek_base: config.deepseek_base.clone(),
            openai_base: config.openai_base.clone(),
            openai_auth_base: config.openai_auth_base.clone(),
            allow_write: config.allow_write,
            context: config.context.clone(),
            models: config.models.clone(),
            dream: config.dream.clone(),
            skills: config.skills.clone(),
            web_enabled: config.web_enabled,
            #[cfg(test)]
            web_test_base: None,
            credentials_dir: None,
            deepseek_key: None,
        }
    }

    pub fn awake_model(&self) -> ModelChoice {
        ModelChoice {
            provider: self.provider.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            inherited_from: None,
        }
    }

    /// A copy whose Awake model is pinned to `choice` (used to resume a task with the
    /// model it started with, whatever the configuration says now).
    pub(crate) fn with_awake(&self, provider: &str, model: &str, effort: &str) -> Settings {
        let mut pinned = self.clone();
        pinned.provider = provider.to_owned();
        pinned.model = model.to_owned();
        pinned.effort = effort.to_owned();
        pinned
    }

    /// Re-reads the model-selection fields from a freshly loaded configuration.
    ///
    /// The control plane (`nico model`, `/model`) edits `config.toml`; a running
    /// service applies it at safe boundaries (the start of a turn or Dreaming
    /// pass) by overlaying only these fields, so paths, endpoints and credentials
    /// never change underneath a live process.
    pub fn refresh_model_selection(&mut self, config: &Config) {
        self.provider = config.provider.clone();
        self.model = config.model.clone();
        self.effort = config.effort.clone();
        self.dream.provider = config.dream.provider.clone();
        self.dream.model = config.dream.model.clone();
        self.dream.effort = config.dream.effort.clone();
        self.context.compaction.provider = config.context.compaction.provider.clone();
        self.context.compaction.model = config.context.compaction.model.clone();
        self.context.compaction.effort = config.context.compaction.effort.clone();
        self.models = config.models.clone();
    }

    /// Dreaming inherits any field it does not configure itself.
    pub fn dream_model(&self) -> ModelChoice {
        ModelChoice {
            provider: self
                .dream
                .provider
                .clone()
                .unwrap_or_else(|| self.provider.clone()),
            model: self
                .dream
                .model
                .clone()
                .unwrap_or_else(|| self.model.clone()),
            effort: self
                .dream
                .effort
                .clone()
                .unwrap_or_else(|| self.effort.clone()),
            inherited_from: self
                .dream
                .effort
                .is_none()
                .then(|| (self.provider.clone(), self.model.clone())),
        }
    }

    /// Model used for Context Compaction: defaults to the active mode's model,
    /// overridden by any explicit `[context.compaction]` fields.
    pub fn compaction_model(&self, mode: Mode) -> ModelChoice {
        let base = match mode {
            Mode::Awake => self.awake_model(),
            Mode::Dreaming => self.dream_model(),
        };
        let inherited_from = self.context.compaction.effort.is_none().then(|| {
            base.inherited_from
                .clone()
                .unwrap_or_else(|| (base.provider.clone(), base.model.clone()))
        });
        ModelChoice {
            provider: self
                .context
                .compaction
                .provider
                .clone()
                .unwrap_or(base.provider),
            model: self.context.compaction.model.clone().unwrap_or(base.model),
            effort: self
                .context
                .compaction
                .effort
                .clone()
                .unwrap_or(base.effort),
            inherited_from,
        }
    }
}

/// Execution control for one continuous agent run (no call-count budgets).
#[derive(Clone, Default)]
pub struct RunOptions {
    /// Cooperative cancellation signal (e.g., Dreaming yielding to an inbound message).
    pub cancel: Option<(Activity, u64)>,
}

impl RunOptions {
    pub fn awake() -> Self {
        Self { cancel: None }
    }
}

/// Metrics and final reply of one completed agent turn (observability only; never a budget).
#[derive(Clone, Debug, Default)]
pub struct TurnReport {
    pub reply: String,
    pub model_calls: u64,
    pub tool_calls: u64,
    pub compactions: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
}

/// Single-operation argument size guard (prevents a single malformed 100 KiB+ tool call
/// from bloating one model call; there is NO cumulative per-turn argument budget).
const MAX_SINGLE_TOOL_CALL_ARGS: usize = 48 * 1024;
/// Single-response parallel tool call sanity guard.
const MAX_PARALLEL_CALLS: usize = 64;
/// Maximum consecutive overflow recovery attempts without progress before marking blocked.
const MAX_CONSECUTIVE_OVERFLOWS: u32 = 3;
/// Maximum consecutive empty/malformed model responses before marking blocked.
const MAX_CONSECUTIVE_EMPTY_RESPONSES: u32 = 3;

/// Detects repeated identical failing tool calls without ever penalizing healthy
/// long-running tasks that keep making progress.
#[derive(Default)]
struct StuckLoopGuard {
    last_signature: Option<(String, String, String)>,
    consecutive_identical_failures: u32,
}

enum LoopVerdict {
    Ok,
    GuideReflection,
    BackoffAndGuide,
    Blocked(String),
}

impl StuckLoopGuard {
    fn record(&mut self, tool_name: &str, args: &str, is_error: bool, output: &str) -> LoopVerdict {
        if !is_error {
            self.last_signature = None;
            self.consecutive_identical_failures = 0;
            return LoopVerdict::Ok;
        }
        let args_digest = crate::runtime::digest(args);
        let err_sig =
            crate::runtime::digest(&session::collapse(&session::truncate_chars(output, 200)));
        let sig = (tool_name.to_owned(), args_digest, err_sig);
        if self.last_signature.as_ref() == Some(&sig) {
            self.consecutive_identical_failures += 1;
        } else {
            self.last_signature = Some(sig);
            self.consecutive_identical_failures = 1;
        }
        match self.consecutive_identical_failures {
            0..=2 => LoopVerdict::Ok,
            3 => LoopVerdict::GuideReflection,
            4..=5 => LoopVerdict::Ok,
            6 => LoopVerdict::BackoffAndGuide,
            7 => LoopVerdict::Ok,
            n => LoopVerdict::Blocked(format!(
                "Repeated identical tool failure: `{tool_name}` failed {n} consecutive times with the same arguments and error ({})",
                session::truncate_chars(&session::collapse(output), 160)
            )),
        }
    }
}

/// Creates directories and the workspace skeleton; safe to call repeatedly.
///
/// Returns what the call created, which is what `workspace init` reports.
pub fn prepare(settings: &Settings) -> Result<workspace::Initialized> {
    workspace::ensure_private_dir(&settings.home)?;
    workspace::ensure_private_dir(&settings.workspace)?;
    auth::ensure_separate(&settings.workspace)?;
    let home = settings.home.canonicalize()?;
    let workspace = settings.workspace.canonicalize()?;
    if home.starts_with(&workspace) || workspace.starts_with(&home) {
        bail!("{}", t("agent.err.overlap"));
    }
    let created = workspace::init(&settings.workspace, &settings.sessions)?;
    auth::ensure_separate_labeled(&settings.sessions, &t("auth.session_dir_label"))?;
    Ok(created)
}

/// Runs one continuous Awake turn in `settings.sessions`, returning the final reply.
pub async fn run_turn(
    settings: &Settings,
    id: &str,
    message: &str,
    stream: bool,
) -> Result<String> {
    let sessions = settings.sessions.clone();
    let report = run_prompt(
        settings,
        Mode::Awake,
        &sessions,
        id,
        message,
        stream,
        RunOptions::awake(),
    )
    .await?;
    Ok(report.reply)
}

/// Runs one Awake turn for a messaging channel (e.g., WeChat iLink).
///
/// User-level `/skill` errors (unknown, disabled, or invalid skill) return a
/// clear reply text instead of failing the turn so the receiver delivers the
/// feedback directly without quarantining the message.
pub async fn run_channel_turn(settings: &Settings, id: &str, message: &str) -> Result<String> {
    if !matches!(
        skills::parse_explicit_command(message),
        skills::ExplicitSkillParse::NotSkillCommand
    ) {
        prepare(settings)?;
        let catalog = skills::discover(
            &settings.workspace,
            &settings.home,
            &settings.skills.extra_dirs,
        )?;
        if let Err(user_msg) = resolve_explicit_skill(message, &catalog) {
            return Ok(user_msg);
        }
    }
    run_turn(settings, id, message, false).await
}

fn resolve_explicit_skill<'a>(
    prompt: &str,
    catalog: &'a skills::Catalog,
) -> std::result::Result<Option<(&'a skills::DiscoveredSkill, String)>, String> {
    match skills::parse_explicit_command(prompt) {
        skills::ExplicitSkillParse::NotSkillCommand => Ok(None),
        skills::ExplicitSkillParse::MissingName => Err(t("skills.explicit.usage")),
        skills::ExplicitSkillParse::Command(cmd) => {
            if let Some(skill) = catalog.find_active(&cmd.name) {
                return Ok(Some((skill, cmd.task)));
            }
            let matches = catalog.matching(&cmd.name, None);
            if matches
                .iter()
                .any(|s| s.status == skills::SkillStatus::Disabled)
            {
                Err(tr("skills.explicit.disabled", &[("name", &cmd.name)]))
            } else if matches
                .iter()
                .any(|s| s.format == skills::SkillFormat::Invalid)
            {
                Err(tr("skills.explicit.invalid", &[("name", &cmd.name)]))
            } else {
                Err(tr("skills.explicit.not_found", &[("name", &cmd.name)]))
            }
        }
    }
}

/// Runs one continuous agent turn: same loop, context window awareness,
/// automatic Context Compaction, and incremental persistence for both modes.
pub async fn run_prompt(
    settings: &Settings,
    mode: Mode,
    session_dir: &Path,
    session_id: &str,
    prompt: &str,
    stream: bool,
    options: RunOptions,
) -> Result<TurnReport> {
    if prompt.trim().is_empty() {
        bail!(
            "{}",
            tr(
                "agent.err.invalid_message",
                &[("bytes", &prompt.len()), ("limit", &0usize)]
            )
        );
    }
    run_loop_internal(
        settings,
        mode,
        session_dir,
        session_id,
        Some(prompt),
        stream,
        options,
    )
    .await
}

/// Resumes an interrupted task in `session_id` after a crash or service restart.
///
/// Replays any finished tool results from `<session>.tools.jsonl`, runs pending
/// (not-yet-started) or pure read-only tool calls, and refuses to blindly re-run
/// any potentially side-effectful tool that was in flight when the crash occurred.
pub async fn resume_session_task(
    settings: &Settings,
    mode: Mode,
    session_dir: &Path,
    session_id: &str,
    stream: bool,
    options: RunOptions,
) -> Result<TurnReport> {
    run_loop_internal(
        settings,
        mode,
        session_dir,
        session_id,
        None,
        stream,
        options,
    )
    .await
}

fn check_cancelled(home: &Path, session_id: &str, cancel: Option<&(Activity, u64)>) -> Result<()> {
    if let Some((activity, mark)) = cancel
        && activity.mark() != *mark
    {
        return Err(RunCancelled.into());
    }
    if task::is_cancel_requested(home, session_id) {
        task::clear_cancel_flag(home, session_id);
        return Err(RunCancelled.into());
    }
    Ok(())
}

/// Resolves credentials and executes one direct model call (used by both the
/// main Agent Loop and the dedicated Context Compaction engine).
pub(crate) async fn call_model_direct(
    settings: &Settings,
    choice: &ModelChoice,
    prompt: model::Prompt<'_>,
    stream: bool,
    cancel: Option<&(Activity, u64)>,
) -> Result<Value> {
    let key = if choice.provider == "deepseek" {
        match &settings.deepseek_key {
            Some(key) => Some(key.clone()),
            None => Some(auth::deepseek()?),
        }
    } else {
        None
    };
    // Compaction, setup and doctor requests resolve the effort against this model's
    // own capabilities (offline: the catalog cache is already warm or absent), so a
    // value inherited from another model is never sent to this one.
    let is_primary = choice.provider == settings.provider && choice.model == settings.model;
    let caps = models::resolve_capabilities_offline(
        settings,
        &choice.provider,
        &choice.model,
        is_primary,
        now_ms(),
    );
    let effort = choice.effort_resolution(&caps);
    call_model(
        settings,
        choice,
        key.as_deref(),
        prompt,
        stream,
        cancel,
        None,
        effort.wire.as_deref(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_loop_internal(
    settings: &Settings,
    mode: Mode,
    session_dir: &Path,
    session_id: &str,
    new_prompt: Option<&str>,
    stream: bool,
    options: RunOptions,
) -> Result<TurnReport> {
    tools::check_execution_policy(settings.allow_write)?;
    prepare(settings)?;
    task::clear_cancel_flag(&settings.home, session_id);

    // A task is bound to the model it started with. Resuming after a crash must not
    // attribute old tool results to a provider that never produced the tool calls, so a
    // recovered Awake task keeps its original provider, model and effort even if the
    // configuration changed in between. (New turns always use the current configuration.)
    let pinned_settings;
    let settings = match task_pin(settings, mode, session_id, new_prompt.is_none()) {
        Some(pinned) => {
            pinned_settings = pinned;
            &pinned_settings
        }
        None => settings,
    };

    let choice = match mode {
        Mode::Awake => settings.awake_model(),
        Mode::Dreaming => settings.dream_model(),
    };
    let is_primary_model = choice.provider == settings.provider && choice.model == settings.model;
    let capabilities = models::resolve_capabilities_async(
        settings,
        &choice.provider,
        &choice.model,
        is_primary_model,
    )
    .await;
    if capabilities.window_source == ContextWindowSource::FallbackConservative
        && let Some(diag) = &capabilities.diagnostic
    {
        eprintln!("{diag}");
    }
    let effort = choice.effort_resolution(&capabilities);
    if effort.status.is_incompatible() || effort.status == EffortStatus::InheritedDropped {
        eprintln!(
            "{}",
            tr(
                "effort.note.not_sent",
                &[
                    ("effort", &effort.configured),
                    ("provider", &choice.provider),
                    ("model", &choice.model),
                ]
            )
        );
    }

    let key = if choice.provider == "deepseek" {
        match &settings.deepseek_key {
            Some(key) => Some(key.clone()),
            None => Some(auth::deepseek()?),
        }
    } else {
        None
    };

    let context = workspace::build_system_prompt_with_skills(
        &settings.workspace,
        Some(&settings.home),
        &settings.skills.extra_dirs,
        mode,
        &settings.context,
    )?;
    if let Some(note) = context.budget_note() {
        eprintln!("{}", tr("agent.note.context_budget", &[("note", &note)]));
    }

    let mut explicit_skill_name: Option<String> = None;
    let mut explicit_skill_section = String::new();
    if mode == Mode::Awake
        && let Some(prompt) = new_prompt
    {
        match resolve_explicit_skill(prompt, &context.skill_catalog) {
            Ok(Some((skill, task_text))) => {
                let body = skills::read_skill_for_activation(skill)?;
                explicit_skill_section = skills::format_explicit_activation(skill, &body);
                if task_text.is_empty() {
                    explicit_skill_section.push_str(
                        "Note: the user did not supply additional task text after `/skill <name>`. Confirm the skill is active and either start its first non-destructive step or ask what they want to run.\n",
                    );
                }
                explicit_skill_name = Some(skill.name.clone());
            }
            Ok(None) => {}
            Err(message) => bail!("{message}"),
        }
    }

    let store = session::Session::open(session_dir, session_id)?;
    let mut docs = tools::Store::open(
        &settings.workspace,
        &settings.sessions,
        tools::Policy {
            allow_write: settings.allow_write,
            supports_vision: capabilities.image_support != model::ImageSupport::Unsupported,
            model_label: format!("{}/{}", choice.provider, choice.model),
        },
    )?
    .with_runtime_boundaries(&settings.home, &settings.skills.extra_dirs, mode);

    if mode == Mode::Awake && settings.web_enabled {
        let web_key = key
            .clone()
            .or_else(|| settings.deepseek_key.clone())
            .or_else(|| match &settings.credentials_dir {
                Some(dir) => std::fs::read_to_string(dir.join("deepseek.key"))
                    .ok()
                    .map(|k| k.trim().to_owned()),
                None => auth::deepseek().ok(),
            });
        if let Some(web_key) = web_key.filter(|k| auth::deepseek_key_usable(k)) {
            let timeout = Duration::from_secs(settings.timeout);
            #[cfg(test)]
            let web = match settings.web_test_base.as_deref() {
                Some(base) => tools::web::Web::at(base, &web_key, timeout),
                None => tools::web::Web::new(&web_key, timeout),
            };
            #[cfg(not(test))]
            let web = tools::web::Web::new(&web_key, timeout);
            docs.web = web.ok();
        }
    }

    let system = context.system + docs.web_guidance() + &explicit_skill_section;
    let tool_definitions = docs.definitions();
    for document in &context.documents {
        if let Some(digest) = &document.digest {
            docs.remember_digest(&document.name, digest);
        }
    }

    // Track task state for Awake runs (Dreaming manages its own checkpoint/run metadata).
    let track_task = mode == Mode::Awake;
    let mut task_record: TaskRecord;
    let mut recovery_tool_steps: Option<Vec<ToolStep>> = None;

    if let Some(prompt) = new_prompt {
        task_record = TaskRecord::new(
            session_id,
            mode.as_str(),
            prompt,
            &choice.provider,
            &choice.model,
        );
        task_record.effort = effort.wire_label().to_owned();
        if track_task {
            let _ = task::save(&settings.home, &task_record);
        }
    } else {
        // Explicit crash recovery path.
        match task::inspect_recovery(&settings.home, &store, session_id)? {
            RecoveryPlan::NoneNeeded => {
                bail!("no interrupted task to resume for session `{session_id}`");
            }
            RecoveryPlan::BlockedNeedsConfirmation { task: blocked, .. } => {
                bail!(
                    "{}",
                    blocked
                        .blocked_reason
                        .unwrap_or_else(|| "task is blocked awaiting confirmation".to_owned())
                );
            }
            RecoveryPlan::ResumeFromModelCall(mut existing) => {
                existing.pid = std::process::id();
                existing.phase = TaskPhase::CallingModel;
                existing.updated_ms = now_ms();
                if track_task {
                    let _ = task::save(&settings.home, &existing);
                }
                task_record = existing;
            }
            RecoveryPlan::ResumeToolBatch {
                mut task,
                recovered_results,
                runnable_calls,
            } => {
                // Persist recovered tool results from `.tools.jsonl` into `.jsonl`
                // WITHOUT re-executing those tools!
                for (call_id, text, _is_error) in recovered_results {
                    let tool_message = json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": text,
                        "_provider": choice.provider,
                        "_model": choice.model,
                        "_recovered": true,
                        "_at": now_ms(),
                    });
                    store.append_message(&tool_message, Some(&task.task_id))?;
                }
                task.pid = std::process::id();
                task.updated_ms = now_ms();
                if track_task {
                    let _ = task::save(&settings.home, &task);
                }
                if !runnable_calls.is_empty() {
                    recovery_tool_steps = Some(runnable_calls);
                }
                task_record = task;
            }
        }
    }

    // Load active context from the latest valid Compaction Record (O(active_window)).
    let active = store.load_active_context()?;
    let mut prior_compaction: Option<CompactionRecord> = active.compaction;
    let mut active_messages: Vec<IndexedMessage> = active.messages;

    // Immediately persist the new user message (incremental persistence from step 0!).
    if let Some(prompt) = new_prompt {
        let mut user_message = json!({"role": "user", "content": prompt, "_at": now_ms()});
        if let Some(skill_name) = explicit_skill_name {
            user_message["_skill"] = json!(skill_name);
        }
        let appended = store.append_message(&user_message, Some(&task_record.task_id))?;
        active_messages.push(IndexedMessage {
            seq: appended.seq,
            start_offset: appended.start_offset,
            end_offset: appended.end_offset,
            message: user_message,
        });
    }

    let mut usage_anchor: Option<UsageAnchor> = None;
    let mut loop_guard = StuckLoopGuard::default();
    let mut consecutive_overflows = 0u32;
    let mut consecutive_empty = 0u32;

    // If recovering runnable (never-started or pure read-only) tool calls from a crash,
    // execute them before resuming the model loop.
    if let Some(steps) = recovery_tool_steps.take() {
        execute_recovered_steps(
            settings,
            &store,
            &docs,
            &choice,
            &mut task_record,
            track_task,
            &mut active_messages,
            &steps,
            options.cancel.as_ref(),
        )
        .await?;
    }

    loop {
        if let Err(err) = check_cancelled(&settings.home, session_id, options.cancel.as_ref()) {
            if track_task {
                task_record.phase = TaskPhase::Cancelled;
                task_record.finished_ms = now_ms();
                task_record.updated_ms = task_record.finished_ms;
                let _ = task::save(&settings.home, &task_record);
            }
            return Err(err);
        }

        // Build model-ready view: [compaction_summary?, ...active_messages].
        let mut request_messages =
            build_request_messages(&prior_compaction, &active_messages, store.path());

        // Trigger point 1/2/3/4: check automatic Context Compaction before every model call.
        if let Some((est_tokens, thresholds)) = compaction::should_compact(
            settings,
            &capabilities,
            &system,
            &tool_definitions,
            &request_messages,
            usage_anchor,
        ) {
            if track_task {
                task_record.phase = TaskPhase::Compacting;
                task_record.updated_ms = now_ms();
                let _ = task::save(&settings.home, &task_record);
            }
            match compaction::compact_active(
                settings,
                mode,
                &store,
                &system,
                &tool_definitions,
                &capabilities,
                prior_compaction.as_ref(),
                &active_messages,
                &context.skill_catalog,
                CompactionReason::Threshold,
                est_tokens,
                options.cancel.as_ref(),
            )
            .await
            {
                Ok(outcome) => {
                    eprintln!(
                        "{}",
                        tr(
                            "agent.note.compacted",
                            &[
                                ("before", &outcome.tokens_before),
                                ("after", &outcome.tokens_after),
                                ("count", &outcome.compacted_messages),
                            ]
                        )
                    );
                    prior_compaction = Some(outcome.record);
                    active_messages = outcome.kept_messages;
                    usage_anchor = None;
                    task_record.compactions += 1;
                    request_messages =
                        build_request_messages(&prior_compaction, &active_messages, store.path());
                }
                Err(err) => {
                    if is_cancelled(&err) {
                        if track_task {
                            task_record.phase = TaskPhase::Cancelled;
                            task_record.finished_ms = now_ms();
                            task_record.updated_ms = task_record.finished_ms;
                            let _ = task::save(&settings.home, &task_record);
                        }
                        return Err(err);
                    }
                    // If proactive compaction failed yet request still fits below usable limit,
                    // preserve session untouched and proceed without losing progress.
                    if est_tokens < thresholds.usable_input_tokens {
                        eprintln!(
                            "{}",
                            tr("agent.note.compaction_deferred", &[("error", &err)])
                        );
                    } else {
                        let reason = format!(
                            "Context compaction failed while context ({est_tokens} tokens) exceeded usable model window ({}): {err}",
                            thresholds.usable_input_tokens
                        );
                        if track_task {
                            task_record.phase = TaskPhase::Blocked;
                            task_record.blocked_reason = Some(reason.clone());
                            task_record.updated_ms = now_ms();
                            let _ = task::save(&settings.home, &task_record);
                        }
                        bail!("{reason}");
                    }
                }
            }
        }

        if track_task {
            task_record.phase = TaskPhase::CallingModel;
            task_record.updated_ms = now_ms();
            let _ = task::save(&settings.home, &task_record);
        }

        let local_estimate_before_call =
            estimate_request_tokens(&system, &tool_definitions, &request_messages, None);

        let model_result = call_model_with_cancel_watch(
            settings,
            session_id,
            &choice,
            key.as_deref(),
            model::Prompt {
                system: &system,
                messages: &request_messages,
                tools: &tool_definitions,
            },
            stream,
            options.cancel.as_ref(),
            Some(capabilities.image_support),
            effort.wire.as_deref(),
        )
        .await;

        let mut response = match model_result {
            Ok(resp) => {
                consecutive_overflows = 0;
                resp
            }
            Err(err) => {
                if is_cancelled(&err) {
                    if track_task {
                        task_record.phase = TaskPhase::Cancelled;
                        task_record.finished_ms = now_ms();
                        task_record.updated_ms = task_record.finished_ms;
                        let _ = task::save(&settings.home, &task_record);
                    }
                    return Err(err);
                }
                // Trigger point 5: recognizable provider ContextOverflowError -> compact & retry!
                if is_context_overflow(&err) && consecutive_overflows < MAX_CONSECUTIVE_OVERFLOWS {
                    consecutive_overflows += 1;
                    eprintln!(
                        "{}",
                        tr("agent.note.overflow_compacting", &[("detail", &err)])
                    );
                    if track_task {
                        task_record.phase = TaskPhase::Compacting;
                        task_record.updated_ms = now_ms();
                        let _ = task::save(&settings.home, &task_record);
                    }
                    let before = local_estimate_before_call.max(capabilities.usable_input_tokens());
                    match compaction::compact_active(
                        settings,
                        mode,
                        &store,
                        &system,
                        &tool_definitions,
                        &capabilities,
                        prior_compaction.as_ref(),
                        &active_messages,
                        &context.skill_catalog,
                        CompactionReason::Overflow,
                        before,
                        options.cancel.as_ref(),
                    )
                    .await
                    {
                        Ok(outcome) => {
                            prior_compaction = Some(outcome.record);
                            active_messages = outcome.kept_messages;
                            usage_anchor = None;
                            task_record.compactions += 1;
                            continue;
                        }
                        Err(comp_err) => {
                            if is_cancelled(&comp_err) {
                                if track_task {
                                    task_record.phase = TaskPhase::Cancelled;
                                    task_record.finished_ms = now_ms();
                                    task_record.updated_ms = task_record.finished_ms;
                                    let _ = task::save(&settings.home, &task_record);
                                }
                                return Err(comp_err);
                            }
                            let reason = format!(
                                "Provider reported context overflow ({err}) and recovery compaction failed: {comp_err}"
                            );
                            if track_task {
                                task_record.phase = TaskPhase::Blocked;
                                task_record.blocked_reason = Some(reason.clone());
                                task_record.updated_ms = now_ms();
                                let _ = task::save(&settings.home, &task_record);
                            }
                            bail!("{reason}");
                        }
                    }
                }
                if track_task {
                    task_record.phase = TaskPhase::Blocked;
                    task_record.blocked_reason = Some(err.to_string());
                    task_record.updated_ms = now_ms();
                    let _ = task::save(&settings.home, &task_record);
                }
                return Err(err);
            }
        };

        task_record.model_calls += 1;

        // Record actual provider token usage for telemetry and calibrated estimation.
        if let Some(usage) = response.get("_usage").and_then(TokenUsage::from_json) {
            task_record.total_input_tokens = task_record
                .total_input_tokens
                .saturating_add(usage.input_tokens);
            task_record.total_output_tokens = task_record
                .total_output_tokens
                .saturating_add(usage.output_tokens);
            usage_anchor = Some(UsageAnchor {
                reported_input_tokens: usage.input_tokens as usize,
                message_count: request_messages.len(),
                local_estimate_at_call: local_estimate_before_call,
            });
            store.update_usage_telemetry(
                usage.input_tokens,
                usage.output_tokens,
                usage.input_tokens as usize,
            );
        }

        if response
            .as_object_mut()
            .and_then(|m| m.remove("_vision_rejected"))
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            docs.disable_vision();
            for entry in &mut active_messages {
                strip_live_image_data(&mut entry.message);
            }
        }

        let calls = response
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        if calls.is_empty() {
            let text = response["content"].as_str().unwrap_or("").to_owned();
            if text.is_empty() {
                consecutive_empty += 1;
                if consecutive_empty >= MAX_CONSECUTIVE_EMPTY_RESPONSES {
                    let msg = t("agent.err.empty_response");
                    if track_task {
                        task_record.phase = TaskPhase::Blocked;
                        task_record.blocked_reason = Some(msg.clone());
                        task_record.updated_ms = now_ms();
                        let _ = task::save(&settings.home, &task_record);
                    }
                    bail!("{msg}");
                }
                tokio::time::sleep(Duration::from_millis(250 * u64::from(consecutive_empty))).await;
                continue;
            }
            let persisted_resp = sanitize_message_for_history(&response);
            let appended = store.append_message(&persisted_resp, Some(&task_record.task_id))?;
            active_messages.push(IndexedMessage {
                seq: appended.seq,
                start_offset: appended.start_offset,
                end_offset: appended.end_offset,
                message: response,
            });
            if track_task {
                task_record.phase = TaskPhase::Completed;
                task_record.pending_tools.clear();
                task_record.finished_ms = now_ms();
                task_record.updated_ms = task_record.finished_ms;
                let _ = task::save(&settings.home, &task_record);
            }
            return Ok(TurnReport {
                reply: text,
                model_calls: task_record.model_calls,
                tool_calls: task_record.tool_calls,
                compactions: task_record.compactions,
                total_input_tokens: task_record.total_input_tokens,
                total_output_tokens: task_record.total_output_tokens,
            });
        }

        consecutive_empty = 0;

        if calls.len() > MAX_PARALLEL_CALLS {
            bail!("too many tool calls in one response");
        }

        // Pre-validate single-call oversized arguments and sensitive web args before persisting.
        let mut prepared_calls: Vec<(String, String, String, Option<String>)> =
            Vec::with_capacity(calls.len());
        for (index, call) in calls.iter().enumerate() {
            let id = call["id"]
                .as_str()
                .context("missing tool call id")?
                .to_owned();
            let name = call["function"]["name"]
                .as_str()
                .context("missing tool name")?
                .to_owned();
            let args = call["function"]["arguments"]
                .as_str()
                .context("missing tool arguments")?
                .to_owned();
            if args.len() > MAX_SINGLE_TOOL_CALL_ARGS {
                let marker = json!({
                    "_refused": format!("{} bytes of arguments exceeded the single-call limit", args.len())
                })
                .to_string();
                replace_tool_arguments(&mut response, index, &id, &marker);
                let refusal = format!(
                    "Tool error: `{name}` received {} bytes of arguments; a single call may use at most {MAX_SINGLE_TOOL_CALL_ARGS} bytes. Split large documents into smaller pieces, or use edit for targeted changes.",
                    args.len()
                );
                prepared_calls.push((id, name, marker, Some(refusal)));
                continue;
            }
            let sensitive = tools::web::is_web(&name)
                && docs
                    .web
                    .as_ref()
                    .is_some_and(|web| web.sensitive_arguments(&args));
            if sensitive {
                let marker = r#"{"_refused":"arguments contained a credential"}"#.to_owned();
                replace_tool_arguments(&mut response, index, &id, &marker);
                prepared_calls.push((
                    id,
                    name,
                    marker,
                    Some(
                        "Web tool refused arguments containing the DeepSeek API credential."
                            .to_owned(),
                    ),
                ));
                continue;
            }
            prepared_calls.push((id, name, args, None));
        }

        // Persist the assistant message with planned tool calls incrementally right now!
        let persisted_assistant = sanitize_message_for_history(&response);
        let assistant_rec =
            store.append_message(&persisted_assistant, Some(&task_record.task_id))?;
        active_messages.push(IndexedMessage {
            seq: assistant_rec.seq,
            start_offset: assistant_rec.start_offset,
            end_offset: assistant_rec.end_offset,
            message: response,
        });

        // Record all planned tool calls as `Pending` in task state BEFORE running any of them.
        if track_task {
            task_record.phase = TaskPhase::ExecutingTool;
            task_record.pending_tools = prepared_calls
                .iter()
                .map(|(id, name, args, _)| ToolStep {
                    call_id: id.clone(),
                    name: name.clone(),
                    arguments: session::truncate_chars(args, 512),
                    side_effect: ToolSideEffect::classify(name),
                    status: ToolCallStatus::Pending,
                    started_ms: 0,
                    finished_ms: 0,
                })
                .collect();
            task_record.updated_ms = now_ms();
            let _ = task::save(&settings.home, &task_record);
        }

        // Execute tool batch with write-lock serialization for local write/edit,
        // releasing the lock around Web calls.
        let mut workspace_lock = None;
        let mut start_local_batch = true;

        for (index, (id, name, args, pre_refusal)) in prepared_calls.iter().enumerate() {
            if let Err(err) = check_cancelled(&settings.home, session_id, options.cancel.as_ref()) {
                if track_task {
                    task_record.phase = TaskPhase::Cancelled;
                    task_record.finished_ms = now_ms();
                    task_record.updated_ms = task_record.finished_ms;
                    let _ = task::save(&settings.home, &task_record);
                }
                return Err(err);
            }

            task_record.tool_calls += 1;

            if let Some(refusal) = pre_refusal {
                store.tool_event(&json!({
                    "state": "started",
                    "call_id": id,
                    "name": name,
                    "_refused": true
                }))?;
                store.tool_event(&json!({
                    "state": "finished",
                    "call_id": id,
                    "name": name,
                    "result": refusal,
                    "is_error": true,
                }))?;
                let tool_message = json!({
                    "role": "tool",
                    "tool_call_id": id,
                    "content": refusal,
                    "_provider": choice.provider,
                    "_model": choice.model,
                    "_at": now_ms(),
                });
                let rec = store.append_message(&tool_message, Some(&task_record.task_id))?;
                active_messages.push(IndexedMessage {
                    seq: rec.seq,
                    start_offset: rec.start_offset,
                    end_offset: rec.end_offset,
                    message: tool_message,
                });
                if track_task && let Some(step) = task_record.pending_tools.get_mut(index) {
                    step.status = ToolCallStatus::Completed;
                    step.finished_ms = now_ms();
                    let _ = task::save(&settings.home, &task_record);
                }
                continue;
            }

            // Transition tool step to `InFlight` BEFORE executing so a crash mid-execution
            // is faithfully distinguishable from `Pending` or `Completed`.
            if track_task && let Some(step) = task_record.pending_tools.get_mut(index) {
                step.status = ToolCallStatus::InFlight;
                step.started_ms = now_ms();
                task_record.updated_ms = step.started_ms;
                let _ = task::save(&settings.home, &task_record);
            }

            store.tool_event(&json!({
                "state": "started",
                "call_id": id,
                "name": name,
                "arguments": serde_json::from_str::<Value>(args).unwrap_or(Value::Null),
                "ts_ms": now_ms(),
            }))?;

            if tools::web::is_web(name) {
                drop(workspace_lock.take());
                start_local_batch = true;
            } else if start_local_batch {
                start_local_batch = false;
                let local_writes = prepared_calls[index..]
                    .iter()
                    .map(|(_, n, _, _)| n.as_str())
                    .take_while(|n| !tools::web::is_web(n))
                    .any(|n| matches!(n, "write" | "edit"));
                if local_writes {
                    workspace_lock = Some(lock_workspace(&settings.home).await?);
                }
            }

            let execution = docs.execute(name, args, options.cancel.as_ref()).await;
            let output = match execution {
                Ok(output) => output,
                Err(error) => {
                    if is_cancelled(&error) {
                        if track_task {
                            task_record.phase = TaskPhase::Cancelled;
                            task_record.finished_ms = now_ms();
                            task_record.updated_ms = task_record.finished_ms;
                            let _ = task::save(&settings.home, &task_record);
                        }
                        return Err(error);
                    }
                    tools::ToolOutput::error(format!("Tool error: {error}"))
                }
            };

            let mut text = output.text;
            let kept_images = output.images;

            // Evaluate abnormal stuck-failure loop guard (never penalizes normal long work).
            let verdict = loop_guard.record(name, args, output.is_error, &text);
            let mut block_after_persist: Option<String> = None;
            match verdict {
                LoopVerdict::Ok => {}
                LoopVerdict::GuideReflection => {
                    text.push_str("\n\n[Runtime notice: this exact tool call has failed repeatedly with the same error. Pause, inspect the root cause, try a genuinely different approach, or explain clearly to the user why you are blocked.]");
                }
                LoopVerdict::BackoffAndGuide => {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    text.push_str("\n\n[Runtime notice: repeated identical tool failures detected again. Do not retry the exact same failing call; change strategy or report the blocker clearly.]");
                }
                LoopVerdict::Blocked(reason) => {
                    block_after_persist = Some(reason);
                }
            }

            let image_meta: Vec<Value> = kept_images
                .iter()
                .map(|img| json!({"mime_type": img.mime_type, "base64_bytes": img.data.len()}))
                .collect();
            let mut finish_event = json!({
                "state": "finished",
                "call_id": id,
                "name": name,
                "result": text,
                "ts_ms": now_ms(),
            });
            if output.is_error {
                finish_event["is_error"] = json!(true);
            }
            if !image_meta.is_empty() {
                finish_event["images"] = json!(image_meta);
            }
            store.tool_event(&finish_event)?;

            let mut tool_message = json!({
                "role": "tool",
                "tool_call_id": id,
                "content": text,
                "_provider": choice.provider,
                "_model": choice.model,
                "_at": now_ms(),
            });
            if !kept_images.is_empty() {
                let images_json: Vec<Value> = kept_images
                    .into_iter()
                    .map(|img| json!({"mime_type": img.mime_type, "data": img.data}))
                    .collect();
                tool_message["_images"] = Value::Array(images_json);
            }

            // Persist stripped history copy incrementally immediately after tool finishes,
            // while keeping live image data in memory for the active model context.
            let persisted_tool_msg = sanitize_message_for_history(&tool_message);
            let rec = store.append_message(&persisted_tool_msg, Some(&task_record.task_id))?;
            active_messages.push(IndexedMessage {
                seq: rec.seq,
                start_offset: rec.start_offset,
                end_offset: rec.end_offset,
                message: tool_message,
            });

            if track_task && let Some(step) = task_record.pending_tools.get_mut(index) {
                step.status = ToolCallStatus::Completed;
                step.finished_ms = now_ms();
                task_record.updated_ms = step.finished_ms;
                let _ = task::save(&settings.home, &task_record);
            }

            if let Some(reason) = block_after_persist {
                if track_task {
                    task_record.phase = TaskPhase::Blocked;
                    task_record.blocked_reason = Some(reason.clone());
                    task_record.updated_ms = now_ms();
                    let _ = task::save(&settings.home, &task_record);
                }
                bail!("{reason}");
            }
        }
        drop(workspace_lock);
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_recovered_steps(
    settings: &Settings,
    store: &session::Session,
    docs: &tools::Store,
    choice: &ModelChoice,
    task_record: &mut TaskRecord,
    track_task: bool,
    active_messages: &mut Vec<IndexedMessage>,
    steps: &[ToolStep],
    cancel: Option<&(Activity, u64)>,
) -> Result<()> {
    for step in steps {
        check_cancelled(&settings.home, &task_record.session_id, cancel)?;
        task_record.tool_calls += 1;
        store.tool_event(&json!({
            "state": "started",
            "call_id": step.call_id,
            "name": step.name,
            "arguments": serde_json::from_str::<Value>(&step.arguments).unwrap_or(Value::Null),
            "recovered": true,
            "ts_ms": now_ms(),
        }))?;
        let mut _lock = None;
        if matches!(step.name.as_str(), "write" | "edit") {
            _lock = Some(lock_workspace(&settings.home).await?);
        }
        let output = match docs.execute(&step.name, &step.arguments, cancel).await {
            Ok(out) => out,
            Err(err) => {
                if is_cancelled(&err) {
                    return Err(err);
                }
                tools::ToolOutput::error(format!("Tool error: {err}"))
            }
        };
        store.tool_event(&json!({
            "state": "finished",
            "call_id": step.call_id,
            "name": step.name,
            "result": output.text,
            "is_error": output.is_error,
            "recovered": true,
            "ts_ms": now_ms(),
        }))?;
        let tool_message = json!({
            "role": "tool",
            "tool_call_id": step.call_id,
            "content": output.text,
            "_provider": choice.provider,
            "_model": choice.model,
            "_at": now_ms(),
        });
        let rec = store.append_message(&tool_message, Some(&task_record.task_id))?;
        active_messages.push(IndexedMessage {
            seq: rec.seq,
            start_offset: rec.start_offset,
            end_offset: rec.end_offset,
            message: tool_message,
        });
        if track_task {
            for s in &mut task_record.pending_tools {
                if s.call_id == step.call_id {
                    s.status = ToolCallStatus::Completed;
                    s.finished_ms = now_ms();
                }
            }
            task_record.updated_ms = now_ms();
            let _ = task::save(&settings.home, task_record);
        }
    }
    Ok(())
}

fn build_request_messages(
    prior_compaction: &Option<CompactionRecord>,
    active_messages: &[IndexedMessage],
    session_path: &Path,
) -> Vec<Value> {
    let mut out =
        Vec::with_capacity(active_messages.len() + usize::from(prior_compaction.is_some()));
    if let Some(comp) = prior_compaction {
        out.push(comp.as_context_message(session_path));
    }
    out.extend(active_messages.iter().map(|m| m.message.clone()));
    out
}

fn replace_tool_arguments(message: &mut Value, index: usize, id: &str, marker: &str) {
    message["tool_calls"][index]["function"]["arguments"] = json!(marker);
    // Codex also keeps a copy of the provider-native function call.
    if let Some(items) = message["_openai_items"].as_array_mut() {
        for item in items
            .iter_mut()
            .filter(|v| v["type"] == "function_call" && v["call_id"] == id)
        {
            item["arguments"] = json!(marker);
        }
    }
}

/// Strips live base64 `data` from `_images` on one message, preserving
/// lightweight metadata.
fn strip_live_image_data(message: &mut Value) {
    if let Some(images) = message.get("_images").and_then(Value::as_array) {
        let slim: Vec<Value> = images
            .iter()
            .map(|img| {
                let mime = img["mime_type"].as_str().unwrap_or("image/unknown");
                let bytes = img["data"]
                    .as_str()
                    .map(str::len)
                    .or_else(|| img["base64_bytes"].as_u64().map(|n| n as usize))
                    .unwrap_or(0);
                json!({
                    "mime_type": mime,
                    "base64_bytes": bytes,
                    "omitted_from_history": true,
                })
            })
            .collect();
        message["_images"] = Value::Array(slim);
    }
}

fn sanitize_message_for_history(message: &Value) -> Value {
    let mut copy = message.clone();
    strip_live_image_data(&mut copy);
    copy
}

/// Settings pinned to an interrupted Awake task's own model, when it differs from the
/// current configuration. `None` for new turns, Dreaming, or an unchanged model.
fn task_pin(settings: &Settings, mode: Mode, session_id: &str, resuming: bool) -> Option<Settings> {
    if !resuming || mode != Mode::Awake {
        return None;
    }
    let record = task::load(&settings.home, session_id).ok().flatten()?;
    if record.mode != "awake" || record.provider.is_empty() || record.model.is_empty() {
        return None;
    }
    let effort = if record.effort.is_empty() {
        crate::effort::AUTO
    } else {
        &record.effort
    };
    let same_model = record.provider == settings.provider && record.model == settings.model;
    // A task also keeps the effort it started with when only that was changed.
    if same_model && effort == settings.effort {
        return None;
    }
    Some(settings.with_awake(&record.provider, &record.model, effort))
}

/// Calls the configured provider, aborting promptly on in-process activity or
/// cross-process `nico task cancel` flag.
#[allow(clippy::too_many_arguments)]
async fn call_model_with_cancel_watch(
    settings: &Settings,
    session_id: &str,
    choice: &ModelChoice,
    key: Option<&str>,
    prompt: model::Prompt<'_>,
    stream: bool,
    cancel: Option<&(Activity, u64)>,
    resolved_image_support: Option<model::ImageSupport>,
    effort: Option<&str>,
) -> Result<Value> {
    let home = settings.home.clone();
    let sid = session_id.to_owned();
    let cancel_file_waiter = async move {
        loop {
            if task::is_cancel_requested(&home, &sid) {
                task::clear_cancel_flag(&home, &sid);
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    tokio::select! {
        res = call_model(settings, choice, key, prompt, stream, cancel, resolved_image_support, effort) => res,
        _ = cancel_file_waiter => Err(RunCancelled.into()),
    }
}

/// Calls the configured provider, optionally aborting when the user becomes active.
#[allow(clippy::too_many_arguments)]
async fn call_model(
    settings: &Settings,
    choice: &ModelChoice,
    key: Option<&str>,
    prompt: model::Prompt<'_>,
    stream: bool,
    cancel: Option<&(Activity, u64)>,
    resolved_image_support: Option<model::ImageSupport>,
    effort: Option<&str>,
) -> Result<Value> {
    let request = async {
        let mut response = if let Some(key) = key {
            model::complete_with_tools(
                &settings.deepseek_base,
                key,
                prompt,
                stream,
                &choice.model,
                settings.timeout,
                resolved_image_support,
                effort,
            )
            .await?
        } else {
            let dir = match &settings.credentials_dir {
                Some(dir) => dir.clone(),
                None => auth::prepare()?,
            };
            openai::Client::new(
                &settings.openai_base,
                &settings.openai_auth_base,
                dir,
                settings.timeout,
            )?
            .complete_with_tools(
                &choice.model,
                effort.unwrap_or(crate::effort::AUTO),
                prompt,
                stream,
                resolved_image_support,
            )
            .await?
        };
        response["_provider"] = json!(choice.provider);
        response["_model"] = json!(choice.model);
        response["_effort"] = json!(effort.unwrap_or(crate::effort::AUTO));
        response["_at"] = json!(now_ms());
        Ok(response)
    };
    match cancel {
        Some((activity, mark)) => {
            tokio::select! {
                result = request => result,
                _ = activity.wait_change(*mark) => Err(RunCancelled.into()),
            }
        }
        None => request.await,
    }
}

#[cfg(test)]
#[path = "agent_web_tests.rs"]
mod web_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stuck_loop_guard_ignores_healthy_progress_and_catches_identical_failures() {
        let mut guard = StuckLoopGuard::default();
        // Hundreds of distinct successful calls are always Ok.
        for i in 0..300 {
            let args = format!(r#"{{"path":"file_{i}.md"}}"#);
            assert!(matches!(
                guard.record("read", &args, false, "ok"),
                LoopVerdict::Ok
            ));
        }
        // Identical failures trigger reflection at 3, backoff at 6, block at 8.
        assert!(matches!(
            guard.record("bash", r#"{"command":"false"}"#, true, "exit 1"),
            LoopVerdict::Ok
        ));
        assert!(matches!(
            guard.record("bash", r#"{"command":"false"}"#, true, "exit 1"),
            LoopVerdict::Ok
        ));
        assert!(matches!(
            guard.record("bash", r#"{"command":"false"}"#, true, "exit 1"),
            LoopVerdict::GuideReflection
        ));
        // Any success resets completely.
        assert!(matches!(
            guard.record("read", r#"{"path":"a"}"#, false, "content"),
            LoopVerdict::Ok
        ));
        for n in 1..=8 {
            let v = guard.record("bash", r#"{"command":"bad"}"#, true, "boom");
            if n == 8 {
                assert!(matches!(v, LoopVerdict::Blocked(_)));
            }
        }
    }
}
