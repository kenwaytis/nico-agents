use crate::{
    auth,
    config::{Config, ContextConfig, DreamConfig, SkillsConfig},
    i18n::{t, tr},
    model, openai,
    runtime::{Activity, RunCancelled, is_cancelled, lock_workspace, now_ms},
    session, skills, tools, workspace,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChoice {
    pub provider: String,
    pub model: String,
    pub effort: String,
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
        }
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
        }
    }
}

/// Per-run budgets. Cancellation is used by scheduled Dreaming to yield.
#[derive(Clone)]
pub struct Limits {
    pub model_calls: u32,
    pub tool_calls: u32,
    pub cancel: Option<(Activity, u64)>,
}

impl Limits {
    pub fn awake() -> Self {
        Self {
            model_calls: 8,
            tool_calls: 32,
            cancel: None,
        }
    }
}

pub struct TurnReport {
    pub reply: String,
    pub model_calls: u32,
    pub tool_calls: u32,
}

/// Inbound user message limit.
const MAX_PROMPT_BYTES: usize = 32 * 1024;
/// Dreaming prompts carry the selected experience plus instructions.
const DREAM_PROMPT_MARGIN: usize = 64 * 1024;
/// Estimated tokens of conversation (history plus current turn) sent per request.
///
/// The session store keeps everything; this only bounds what one request carries,
/// so a long session can never exceed the provider's context window.
const REQUEST_CONTEXT_TOKENS: usize = 12_000;
/// Cumulative tool output accepted in one turn, so one request stays bounded.
const TURN_TOOL_OUTPUT_BYTES: usize = 48 * 1024;
/// Largest arguments one tool call may carry (roughly one document body).
const MAX_TOOL_CALL_ARGS: usize = 48 * 1024;
/// Cumulative tool-call arguments accepted in one turn.
const TURN_TOOL_CALL_ARGS: usize = 64 * 1024;
/// Hard ceiling for the messages of one Awake turn. A turn that grows past it is
/// abandoned before the next model call, so the request stays inside a 64k window.
const AWAKE_TURN_TOKENS: usize = 36_000;
/// Same for Dreaming, whose prompt already carries the selected experience.
const DREAM_TURN_TOKENS: usize = 44_000;
const MAX_PARALLEL_CALLS: usize = 8;
/// Maximum number of images returned by tools within a single turn.
const MAX_TURN_IMAGES: usize = 4;
/// Cumulative base64 image payload accepted in one turn (8 MiB).
const MAX_TURN_IMAGE_BASE64_BYTES: usize = 8 * 1024 * 1024;
/// Estimated token cost per active inline image for request budget tracking.
const ESTIMATED_IMAGE_TOKENS: usize = 1_000;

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

/// Runs one Awake turn in `settings.sessions`, returning the final reply.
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
        Limits::awake(),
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

/// Runs one agent turn: same loop and context pipeline for both modes.
///
/// The session directory and id are explicit so Dreaming can keep its own
/// transcripts out of the user's conversation history.
pub async fn run_prompt(
    settings: &Settings,
    mode: Mode,
    session_dir: &Path,
    session_id: &str,
    prompt: &str,
    stream: bool,
    limits: Limits,
) -> Result<TurnReport> {
    let limit = match mode {
        Mode::Awake => MAX_PROMPT_BYTES,
        Mode::Dreaming => settings
            .dream
            .experience_bytes
            .saturating_add(DREAM_PROMPT_MARGIN),
    };
    if prompt.trim().is_empty() || prompt.len() > limit {
        bail!(
            "{}",
            tr(
                "agent.err.invalid_message",
                &[("bytes", &prompt.len()), ("limit", &limit)]
            )
        );
    }
    tools::check_execution_policy(settings.allow_write)?;
    prepare(settings)?;
    let choice = match mode {
        Mode::Awake => settings.awake_model(),
        Mode::Dreaming => settings.dream_model(),
    };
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
    if mode == Mode::Awake {
        match resolve_explicit_skill(prompt, &context.skill_catalog) {
            Ok(Some((skill, task))) => {
                let body = skills::read_skill_for_activation(skill)?;
                explicit_skill_section = skills::format_explicit_activation(skill, &body);
                if task.is_empty() {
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
            supports_vision: model::supports_image_input(&choice.provider, &choice.model),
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
    // Core documents were read into the system prompt: treat that as the baseline
    // for stale-write detection, exactly like a `read` tool call.
    for document in &context.documents {
        if let Some(digest) = &document.digest {
            docs.remember_digest(&document.name, digest);
        }
    }
    let mut messages = store.load()?;
    let mut user_message = json!({"role":"user", "content": prompt, "_at": now_ms()});
    if let Some(skill_name) = explicit_skill_name {
        user_message["_skill"] = json!(skill_name);
    }
    messages.push(user_message);
    let start = messages.len() - 1;
    let mut model_calls = 0u32;
    let mut tool_calls = 0u32;
    let mut tool_output = 0usize;
    let mut turn_args = 0usize;
    let mut turn_images = 0usize;
    let mut turn_image_bytes = 0usize;
    let mut trimmed = false;
    loop {
        if model_calls >= limits.model_calls {
            bail!(
                "{}",
                tr("agent.err.model_budget", &[("limit", &limits.model_calls)])
            );
        }
        model_calls += 1;
        let ceiling = match mode {
            Mode::Awake => AWAKE_TURN_TOKENS,
            Mode::Dreaming => DREAM_TURN_TOKENS,
        };
        let current_cost: usize = messages[start..].iter().map(message_tokens).sum();
        if current_cost > ceiling {
            bail!(
                "{}",
                tr(
                    "agent.err.turn_budget",
                    &[("cost", &current_cost), ("ceiling", &ceiling)]
                )
            );
        }
        let keep_from = request_start(&messages, start, REQUEST_CONTEXT_TOKENS);
        if keep_from > 0 && !trimmed {
            trimmed = true;
            eprintln!(
                "{}",
                tr(
                    "agent.note.context_trimmed",
                    &[
                        ("kept", &(messages.len() - keep_from)),
                        ("total", &messages.len())
                    ]
                )
            );
        }
        let reload_note = if keep_from > 0 {
            let trimmed_skills = skills::activated_skills_in_messages(
                &messages[..keep_from],
                &context.skill_catalog,
                &settings.workspace,
            );
            if trimmed_skills.is_empty() {
                None
            } else {
                let list: Vec<String> = trimmed_skills
                    .iter()
                    .map(|s| format!("{} ({})", s.name, s.prompt_path))
                    .collect();
                Some(format!(
                    "\n# Context trimming notice\nEarlier turns in this session were trimmed to fit the request budget. Previously activated skill(s) from trimmed turns: {}. If still relevant to the current task, re-read the SKILL.md file with `read` before continuing.\n",
                    list.join(", ")
                ))
            }
        } else {
            None
        };
        let effective_system = match &reload_note {
            Some(note) => format!("{system}{note}"),
            None => system.clone(),
        };
        let mut response = call_model(
            settings,
            &choice,
            key.as_deref(),
            model::Prompt {
                system: &effective_system,
                messages: &messages[keep_from..],
                tools: &tool_definitions,
            },
            stream,
            limits.cancel.as_ref(),
        )
        .await?;
        if response
            .as_object_mut()
            .and_then(|m| m.remove("_vision_rejected"))
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            // Provider rejected inline images for this model: disable vision for
            // remaining tool calls in this turn and strip already-buffered image
            // payloads so subsequent requests do not re-trigger the 400.
            docs.disable_vision();
            for msg in &mut messages[start..] {
                strip_live_image_data(msg);
            }
        }
        let calls = response
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        messages.push(response.clone());
        if calls.is_empty() {
            let text = response["content"].as_str().unwrap_or("");
            if text.is_empty() {
                bail!("{}", t("agent.err.empty_response"));
            }
            let persisted = sanitize_for_history(&messages[start..]);
            store.append(&persisted)?;
            return Ok(TurnReport {
                reply: text.to_owned(),
                model_calls,
                tool_calls,
            });
        }
        if calls.len() > MAX_PARALLEL_CALLS {
            bail!("too many tool calls in one response");
        }
        // Keep the existing write-batch serialization for local tools, but
        // split a mixed batch at each Web call so network I/O holds no lock.
        let mut workspace_lock = None;
        let mut start_local_batch = true;
        let assistant = messages.len() - 1;
        for (index, call) in calls.iter().enumerate() {
            if let Some((activity, mark)) = limits.cancel.as_ref()
                && activity.mark() != *mark
            {
                return Err(RunCancelled.into());
            }
            let id = call["id"].as_str().context("missing tool call id")?;
            let name = call["function"]["name"]
                .as_str()
                .context("missing tool name")?;
            let args = call["function"]["arguments"]
                .as_str()
                .context("missing tool arguments")?;
            if tool_calls >= limits.tool_calls {
                bail!(
                    "{}",
                    tr("agent.err.tool_budget", &[("limit", &limits.tool_calls)])
                );
            }
            tool_calls += 1;
            // Oversized arguments would enter the next request and could push it
            // past the model's window, so the call is refused before execution and
            // the replayed call keeps a small marker instead of the body.
            let oversized = args.len() > MAX_TOOL_CALL_ARGS
                || turn_args.saturating_add(args.len()) > TURN_TOOL_CALL_ARGS;
            if oversized {
                let marker = json!({
                    "_refused": format!("{} bytes of arguments exceeded the per-call or per-turn limit", args.len())
                });
                replace_tool_arguments(&mut messages[assistant], index, id, &marker.to_string());
                store.tool_event(
                    &json!({"state":"started", "call_id":id, "name":name, "_refused": args.len()}),
                )?;
                let refusal = format!(
                    "Tool error: `{name}` received {} bytes of arguments; one call may use at most {MAX_TOOL_CALL_ARGS} bytes and one turn {TURN_TOOL_CALL_ARGS}. Split large documents into smaller pieces, or use edit for targeted changes.",
                    args.len()
                );
                store.tool_event(
                    &json!({"state":"finished", "call_id":id, "name":name, "result":refusal}),
                )?;
                messages.push(json!({"role":"tool", "tool_call_id":id, "content":refusal, "_provider":choice.provider, "_model":choice.model}));
                continue;
            }
            turn_args = turn_args.saturating_add(args.len());
            let sensitive = tools::web::is_web(name)
                && docs
                    .web
                    .as_ref()
                    .is_some_and(|web| web.sensitive_arguments(args));
            let args = if sensitive {
                let marker = r#"{"_refused":"arguments contained a credential"}"#;
                replace_tool_arguments(&mut messages[assistant], index, id, marker);
                marker
            } else {
                args
            };
            store.tool_event(&json!({"state":"started", "call_id":id, "name":name, "arguments":serde_json::from_str::<Value>(args).unwrap_or(Value::Null)}))?;
            if tools::web::is_web(name) {
                drop(workspace_lock.take());
                start_local_batch = true;
            } else if start_local_batch {
                start_local_batch = false;
                let local_writes = calls[index..]
                    .iter()
                    .map(|call| call["function"]["name"].as_str().unwrap_or(""))
                    .take_while(|name| !tools::web::is_web(name))
                    .any(|name| matches!(name, "write" | "edit"));
                if local_writes {
                    workspace_lock = Some(lock_workspace(&settings.home).await?);
                }
            }
            let execution = if sensitive {
                Ok(tools::ToolOutput::error(
                    "Web tool refused arguments containing the DeepSeek API credential.",
                ))
            } else {
                docs.execute_budgeted(
                    name,
                    args,
                    limits.cancel.as_ref(),
                    TURN_TOOL_OUTPUT_BYTES.saturating_sub(tool_output),
                )
                .await
            };
            let output = match execution {
                Ok(output) => output,
                Err(error) => {
                    if is_cancelled(&error) {
                        return Err(error);
                    }
                    tools::ToolOutput::error(format!("Tool error: {error}"))
                }
            };
            let mut text = bound_tool_output(output.text, tool_output);
            tool_output += text.len();

            let mut kept_images = Vec::new();
            let mut omitted_images = 0usize;
            for img in output.images {
                if turn_images >= MAX_TURN_IMAGES
                    || turn_image_bytes.saturating_add(img.data.len()) > MAX_TURN_IMAGE_BASE64_BYTES
                {
                    omitted_images += 1;
                    continue;
                }
                turn_images += 1;
                turn_image_bytes = turn_image_bytes.saturating_add(img.data.len());
                kept_images.push(img);
            }
            if omitted_images > 0 {
                text.push_str(&format!(
                    "\n[image budget: {omitted_images} image(s) omitted; limit is {MAX_TURN_IMAGES} images per turn]"
                ));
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
            });
            if !kept_images.is_empty() {
                let images_json: Vec<Value> = kept_images
                    .into_iter()
                    .map(|img| json!({"mime_type": img.mime_type, "data": img.data}))
                    .collect();
                tool_message["_images"] = Value::Array(images_json);
            }
            messages.push(tool_message);
        }
    }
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

/// Keeps the cumulative tool output of one turn inside its budget.
fn bound_tool_output(result: String, used: usize) -> String {
    if used >= TURN_TOOL_OUTPUT_BYTES {
        return format!(
            "Tool error: this turn already received {used} bytes of tool output (limit {TURN_TOOL_OUTPUT_BYTES}). Answer with what you have, or continue in a new message."
        );
    }
    if used + result.len() <= TURN_TOOL_OUTPUT_BYTES {
        return result;
    }
    let mut cut = TURN_TOOL_OUTPUT_BYTES - used;
    while cut > 0 && !result.is_char_boundary(cut) {
        cut -= 1;
    }
    format!(
        "{}\n[tool output: {} of {} bytes shown; this turn's output budget is nearly exhausted, so narrow the request or continue in a new message]",
        &result[..cut],
        cut,
        result.len()
    )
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

/// Strips large base64 image payloads before persisting a finished turn to
/// `sessions/<id>.jsonl`, leaving lightweight metadata so history stays compact
/// and bounded.
fn sanitize_for_history(messages: &[Value]) -> Vec<Value> {
    messages
        .iter()
        .map(|message| {
            let mut copy = message.clone();
            strip_live_image_data(&mut copy);
            copy
        })
        .collect()
}

/// Estimated tokens of one message as the provider will receive it.
fn message_tokens(message: &Value) -> usize {
    let mut tokens = 0;
    if let Some(content) = message["content"].as_str() {
        tokens += workspace::estimate_tokens(content);
    }
    if let Some(reasoning) = message["reasoning_content"].as_str() {
        tokens += workspace::estimate_tokens(reasoning);
    }
    if let Some(calls) = message["tool_calls"].as_array() {
        for call in calls {
            if let Some(arguments) = call["function"]["arguments"].as_str() {
                tokens += workspace::estimate_tokens(arguments);
            }
        }
    }
    if let Some(images) = message.get("_images").and_then(Value::as_array) {
        let live_count = images
            .iter()
            .filter(|img| img["data"].as_str().is_some_and(|d| !d.is_empty()))
            .count();
        tokens += live_count * ESTIMATED_IMAGE_TOKENS;
    }
    tokens
}

/// First message to send: the oldest point that keeps the request inside budget.
///
/// Only whole earlier turns are dropped, so assistant tool calls and their tool
/// results always stay together, and the current turn is never truncated.
fn request_start(messages: &[Value], current: usize, budget: usize) -> usize {
    let current_cost: usize = messages[current..].iter().map(message_tokens).sum();
    let mut remaining = budget.saturating_sub(current_cost);
    let mut starts: Vec<usize> = (0..current)
        .filter(|&index| messages[index]["role"] == "user")
        .collect();
    if starts.first().copied() != Some(0) {
        starts.insert(0, 0);
    }
    let mut keep = current;
    for (position, &begin) in starts.iter().enumerate().rev() {
        let end = starts.get(position + 1).copied().unwrap_or(current);
        let cost: usize = messages[begin..end].iter().map(message_tokens).sum();
        if cost > remaining {
            break;
        }
        remaining -= cost;
        keep = begin;
    }
    keep
}

/// Calls the configured provider, optionally aborting when the user becomes active.
async fn call_model(
    settings: &Settings,
    choice: &ModelChoice,
    key: Option<&str>,
    prompt: model::Prompt<'_>,
    stream: bool,
    cancel: Option<&(Activity, u64)>,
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
            .complete_with_tools(&choice.model, &choice.effort, prompt, stream)
            .await?
        };
        if choice.provider == "deepseek" {
            response["_provider"] = json!("deepseek");
            response["_model"] = json!(choice.model);
        }
        Ok::<Value, anyhow::Error>(response)
    };
    match cancel {
        None => request.await,
        Some((activity, mark)) => {
            tokio::select! {
                result = request => result,
                _ = activity.wait_change(*mark) => Err(RunCancelled.into()),
            }
        }
    }
}

#[cfg(test)]
#[path = "agent_web_tests.rs"]
mod web_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(role: &str, content: &str) -> Value {
        json!({"role": role, "content": content})
    }

    #[test]
    fn request_start_keeps_the_current_turn() {
        let messages = vec![
            turn("user", "older question"),
            turn("assistant", "older answer"),
            turn("user", "current question"),
        ];
        // Even with no budget left, the current turn is sent.
        assert_eq!(request_start(&messages, 2, 0), 2);
        // With enough room, history is kept.
        assert_eq!(request_start(&messages, 2, 10_000), 0);
    }

    #[test]
    fn request_start_drops_whole_turns_only() {
        let long = "历".repeat(3_000);
        let messages = vec![
            turn("user", &long),
            turn("assistant", &long),
            turn("user", &long),
            turn("assistant", &long),
            turn("user", "current"),
        ];
        let start = request_start(&messages, 4, 4_000);
        assert!(start > 0, "old turns should be dropped");
        assert_eq!(messages[start]["role"], "user", "must not start mid-turn");
        assert!(start <= 4);
    }

    #[test]
    fn tool_output_is_bounded_per_turn() {
        let big = "x".repeat(TURN_TOOL_OUTPUT_BYTES + 100);
        let bounded = bound_tool_output(big, 0);
        assert!(bounded.len() <= TURN_TOOL_OUTPUT_BYTES + 300);
        assert!(bounded.contains("narrow the request"));
        let refused = bound_tool_output("small".into(), TURN_TOOL_OUTPUT_BYTES);
        assert!(refused.contains("already received"));
        assert_eq!(bound_tool_output("small".into(), 0), "small");
    }
}
